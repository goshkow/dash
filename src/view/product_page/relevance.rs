use super::*;
use std::collections::HashSet;

impl Launcher {
    fn library_examples(&self, game: &Game) -> Vec<usize> {
        let mut matches = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, other)| self.public_game(other))
            .filter_map(|(i, other)| {
                let similarity = browse::similarity(game, other);
                (similarity > 0.).then_some((i, similarity, other.time))
            })
            .collect::<Vec<_>>();
        // Playtime breaks ties between similar titles. A purchase alone
        // doesn't imply that the player has spent any time in the game.
        matches.sort_by(|a, b| {
            (b.2 > 0)
                .cmp(&(a.2 > 0))
                .then_with(|| b.1.total_cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
        });
        let mut names = HashSet::from([model::recommendation_key(&game.title)]);
        let mut apps = HashSet::from([game.steam]);
        matches
            .into_iter()
            .filter_map(|(i, _, _)| {
                let other = &self.games[i];
                let key = model::recommendation_key(&other.title);
                (!key.is_empty()
                    && names.insert(key)
                    && (other.steam == 0 || apps.insert(other.steam)))
                .then_some(i)
            })
            .take(2)
            .collect()
    }

    fn product_activity(
        &self,
        game: &Game,
        (owners, wishlist): (Vec<usize>, Vec<usize>),
    ) -> Vec<(&'static str, Vec<usize>)> {
        let mut groups = vec![
            ("Сейчас в игре", self.players(game).collect()),
            ("В библиотеке", owners),
            ("В желаемом", wishlist),
            (
                "Играли раньше",
                self.played_before(game)
                    .into_iter()
                    .map(|(i, _)| i)
                    .collect(),
            ),
        ];
        // Give each friend their most specific confirmed status. Cross-store
        // identities require an explicit link, never a shared display name.
        let mut seen = HashSet::new();
        groups.retain_mut(|(_, ids)| {
            ids.retain(|&i| {
                let friend = &self.rt.contacts[i];
                let identity = friend
                    .linked_steam
                    .map_or((friend.store, friend.id), |id| (Store::Steam, id));
                friend.availability != Availability::Private
                    && (identity.1 == 0 || seen.insert(identity))
            });
            !ids.is_empty()
        });
        groups
    }

    pub(super) fn relevance_panel(
        &self,
        i: usize,
        data: &Details,
        w: f32,
        cx: &mut Cx,
    ) -> (Div, f32, Vec<usize>) {
        // Pages opened directly may lack the catalog's Steam ID or tags.
        // Use the resolved page data locally without changing any license.
        let mut game = std::borrow::Cow::Borrowed(&self.games[i]);
        if self.hidden(&game) || self.rt.prefs.private.contains(&game.uid) {
            return (div(), 0., vec![]);
        }
        let steam = self.stores(i).0;
        if game.steam != steam {
            if self.blocked(steam, &game.title) {
                return (div(), 0., vec![]);
            }
            game.to_mut().steam = steam;
        }
        if game.tags.is_empty() && !data.tag_ids.is_empty() {
            game.to_mut().tags.clone_from(&data.tag_ids);
        }
        let examples = self.library_examples(&game);
        let activity = self.product_activity(&game, self.product_friends(game.steam));
        if examples.is_empty() && activity.is_empty() {
            return (div(), 0., vec![]);
        }
        let compact = w < 350.;
        let pad = if compact { 16. } else { 20. };
        let body = w - pad * 2.;
        let heading = if examples.is_empty() {
            "Активность друзей"
        } else if examples.iter().any(|&id| self.games[id].time == 0) {
            "Похожие игры в библиотеке"
        } else if examples.len() == 1 {
            "Вы играли в похожую игру"
        } else {
            "Вы играли в похожие игры"
        };
        let mut card = panel(0., 0., w, 0., CORNER).child(label(
            pad,
            pad + 10.,
            body,
            heading,
            if compact { 17. } else { 19. },
            BOLD,
            WHITE,
        ));
        let mut y = pad + 28.;
        if !examples.is_empty() {
            for &id in &examples {
                let related = &self.games[id];
                let time = match related.time {
                    0 => "В библиотеке".to_owned(),
                    t if t < 60 => format!("{t} мин"),
                    t => duration(t),
                };
                let art_w = if compact { 62. } else { 76. };
                let x = art_w + 18.;
                let row = rect(pad - 6., y, body + 12., 52.)
                    .rounded(px(9.))
                    .child(rect(6., 8., art_w, 36.).child(picture(
                        related.key,
                        Small,
                        art_w,
                        36.,
                        6.,
                    )))
                    .child(label(
                        x,
                        15.,
                        body - x,
                        related.title.clone(),
                        15.,
                        MED,
                        BRIGHT,
                    ))
                    .child(glyph(
                        x,
                        36.,
                        if related.time == 0 {
                            "library"
                        } else {
                            "clock"
                        },
                        14.,
                        MUTED,
                    ))
                    .child(label(x + 20., 36., body - x - 20., time, 14., REG, SOFT));
                card = card.child(
                    click(format!("related-library-{id}"), row, A::Go(P::Game(id)), cx)
                        .hover(|s| s.bg(rgb(HOVER))),
                );
                y += 52.;
            }
            if !activity.is_empty() {
                card = card.child(rect(pad, y + 10., body, 1.).bg(rgb(EDGE)));
                y += 30.;
                card = card.child(label(pad, y, body, "Друзья", 15., MED, SOFT));
                y += 14.;
            }
        }
        if !activity.is_empty() {
            for (status, ids) in activity {
                let shown = ids.len().min(((body - 180.) / 28.).clamp(1., 4.) as usize);
                let avatars = body - 28. * shown as f32 - 6.;
                let mut names = ids
                    .iter()
                    .take(shown)
                    .map(|&id| self.rt.contacts[id].name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                if ids.len() > shown {
                    names.push_str(&format!(" и ещё {}", ids.len() - shown));
                }
                let tone = if status == "Сейчас в игре" {
                    GREEN
                } else {
                    BRIGHT
                };
                card = card
                    .child(label(
                        pad,
                        y + 15.,
                        avatars - 8.,
                        format!("{status}  ·  {}", ids.len()),
                        15.,
                        MED,
                        tone,
                    ))
                    .child(label(pad, y + 35., avatars - 8., names, 14., REG, MUTED));
                for (n, &id) in ids.iter().take(shown).enumerate() {
                    let face = rect(pad + avatars + n as f32 * 28., y + 8., 34., 34.)
                        .rounded_full()
                        .bg(rgb(PANEL))
                        .child(rect(2., 2., 30., 30.).child(self.avatar(id, 30., false)));
                    card = card.child(
                        click(
                            format!("related-friend-{id}"),
                            face,
                            self.friend_profile_action(id),
                            cx,
                        )
                        .hover(|s| s.bg(rgb(SOFT))),
                    );
                }
                y += 50.;
            }
        }
        let height = y + pad - 6.;
        (card.h(px(height)), height, examples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn title(id: u32, name: &str, minutes: u32) -> Game {
        let mut g = Game::new(
            "custom",
            name,
            Store::Steam,
            (0, minutes),
            0,
            '-',
            "",
            None,
            0,
        );
        g.steam = id;
        g.uid = format!("steam:{id}");
        g.tags = vec![1718, 3814];
        g
    }

    #[gpui::test]
    fn recommendations_use_real_library_time_and_skip_duplicate_editions(cx: &mut TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, cx| {
            app.games = vec![
                title(1, "Across", 0),
                title(2, "Across Deluxe Edition", 800),
                title(3, "Forest", 601),
                title(4, "Forest Complete Edition", 610),
                title(5, "Road", 0),
                title(6, "Hidden", 999),
                title(7, "Private", 997),
                title(8, "Store offer", 998),
            ];
            app.rt.prefs.hidden.insert(app.games[5].uid.clone());
            app.rt.prefs.private.insert(app.games[6].uid.clone());
            app.games[7].owned = false;
            assert_eq!(app.library_examples(&app.games[0]), [3, 4]);
            app.games[0].tags.clear();
            let mut data = Details::default();
            assert_eq!(app.relevance_panel(0, &data, 286., cx).1, 0.);
            data.tag_ids = vec![1718, 3814];
            assert!(app.relevance_panel(0, &data, 286., cx).1 > 0.);
            assert!(app.games[0].tags.is_empty());
            app.rt.prefs.private.insert(app.games[0].uid.clone());
            assert_eq!(app.relevance_panel(0, &data, 286., cx).1, 0.);
        });
    }

    #[gpui::test]
    fn linked_accounts_count_once_and_private_history_is_ignored(cx: &mut TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, _| {
            app.rt = runtime::Runtime::preview();
            let game = title(99, "Example", 0);
            let contacts = &mut app.rt.contacts;
            contacts.truncate(6);
            for (i, person) in contacts.iter_mut().enumerate() {
                person.clear_presence();
                person.store = Store::Steam;
                person.id = 42 + i as u64;
                person.name = "Same name".into();
                person.played.insert("steam:99".into(), 5);
            }
            contacts[1].store = Store::Epic;
            contacts[1].linked_steam = Some(42);
            contacts[1].availability = Availability::Online;
            contacts[1].game = game.title.clone();
            contacts[2].availability = Availability::Private;
            assert_eq!(
                app.product_activity(&game, (vec![0, 2, 4], vec![0, 4, 5])),
                [
                    ("Сейчас в игре", vec![1]),
                    ("В библиотеке", vec![4]),
                    ("В желаемом", vec![5]),
                    ("Играли раньше", vec![3]),
                ]
            );
        });
    }
}
