mod rows;
use super::*;

fn focus_rim(x: f32, w: f32, h: f32, seconds: f32) -> Div {
    let turn = (seconds / 9.).fract();
    let phase = turn * std::f32::consts::TAU;
    let (dy, dx) = phase.sin_cos();
    let light = linear_gradient(
        90. + turn * 360.,
        linear_color_stop(rgb(0x9ca5b3), 0.08),
        linear_color_stop(rgb(0xf6fcff), 0.85),
    );
    rect(x - 4., 6., w + 8., h + 8.)
        .rounded(px(16.))
        .bg(light)
        .shadow(vec![BoxShadow {
            offset: point(px(dx * 1.6), px(dy * 1.6)),
            blur_radius: px(5.),
            spread_radius: px(0.),
            color: rgba(0xb7dcff30).into(),
            inset: false,
        }])
        .child(rect(2., 2., w + 4., h + 4.).rounded(px(14.)).bg(rgb(BG)))
}

pub(crate) fn columns(w: f32) -> usize {
    if w > 1510. {
        6
    } else if w > 1050. {
        5
    } else if w > 800. {
        4
    } else {
        3
    }
}
pub(crate) fn grid(w: f32, _h: f32) -> (usize, f32, f32) {
    let n = columns(w);
    let gap = if w < 800. { 12. } else { 16. };
    (n, (w + gap) / n as f32 - gap, gap)
}
pub(crate) fn first_card(selected: usize, cols: usize, len: usize) -> usize {
    (selected / cols * cols).min(len.saturating_sub(cols))
}
pub(crate) fn tile_height(w: f32, h: f32) -> f32 {
    (grid(w, h).1 * 0.565).min(h * 0.235).round()
}
pub(crate) fn shelf_gap(_: f32) -> f32 {
    40.
}
pub(crate) fn hero_bounds(w: f32, h: f32, offset: f32) -> [f32; 4] {
    [
        0.,
        -offset,
        w,
        (h - 62. - tile_height(w, h) - shelf_gap(h)).max(304.),
    ]
}

pub(super) fn scene(g: &Game, w: f32, h: f32) -> Div {
    let iw = if g.custom_art(Hero) {
        w
    } else {
        (h * 3.097).max(w)
    };
    let dark = art::dark_logo(g.library_art(Logo));
    let key = ArtSource::Library.key(g, Hero);
    rect(0., 0., w, h)
        .overflow_hidden()
        .bg(rgb(BG))
        .when(local_art_fallback(g, Hero), |d| d.child(local_background(g, w, h, 0.)))
        .when(key != "custom", |d| {
            d.child(
                picture(key, Hero, iw, h, 0.)
                    .absolute()
                    .left(px((w - iw) * 0.58))
                    .top_0(),
            )
        })
        .child(fade(
            w,
            h,
            90.,
            if dark { 0xfff3c33a } else { 0x100f10f9 },
            0x0e0d0e00,
            0.65,
        ))
        .child(fade(
            w,
            h,
            180.,
            if dark { 0x101010ec } else { 0x101010ad },
            0x10101000,
            if dark { 0.40 } else { 0.30 },
        ))
        .when(dark, |v| {
            v.child(fade(w, h, 0., 0x121212ee, 0x12121200, 0.50))
        })
        .child(fade(w, h, 0., 0x181818ff, 0x18181800, 0.48))
        .child(fade(w, h, 0., 0x181818ff, 0x18181800, 0.21))
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum GameAccess {
    Ready,
    Repair(u64),
    Checking,
    SignIn(Store),
    Retry,
    Missing(Store),
    Source,
    Owner,
}

impl Launcher {
    fn summary(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let owned = self.games.iter().filter(|g| self.public_game(g));
        let hours = owned.clone().map(|g| g.time).sum::<u32>() / 60;
        let recent = owned.clone().filter(|g| g.recent > 0).count();
        let metrics = [
            (recent.to_string(), "Игр за 14 дней", P::Stats),
            (owned.count().to_string(), "Игр в библиотеке", P::Games),
            (
                if hours >= 1000 {
                    format!("{} {:03}", hours / 1000, hours % 1000)
                } else {
                    hours.to_string()
                },
                "Часов в игре",
                P::Stats,
            ),
            (format!("{} ГБ", self.usage('*')), "На диске", P::Storage),
        ];
        let col = w / metrics.len() as f32;
        let large = col >= 210.;
        let mut d = rect(0., 0., w, h);
        for (i, (value, title, page)) in metrics.into_iter().enumerate() {
            let x = i as f32 * col;
            if i > 0 {
                d = d.child(rect(x, (h - 44.) * 0.5, 1., 44.).bg(rgb(EDGE)));
            }
            let stat = rect(x + 6., 10., col - 12., h - 20.)
                .rounded(px(11.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(2.))
                .child(font(value, if large { 26. } else { 21. }, BOLD, WHITE))
                .child(font(title, if large { 14. } else { 12. }, REG, MUTED));
            d = d.child(
                click(format!("stat{i}"), stat, A::Go(page), cx).hover(|s| s.bg(rgb(HOVER))),
            );
        }
        d
    }
    // Display rows include installed copies and the restored catalog. Only a
    // live owner of the actual launch target can make a store action ready.
    pub(crate) fn source_access(&self, target: &Target) -> GameAccess {
        self.source_access_for(target, false)
    }

    pub(crate) fn installed_source_access(&self, source: &Launch) -> GameAccess {
        self.source_access_for(&source.target, source.dir.is_absolute())
    }

    fn source_access_for(&self, target: &Target, installed: bool) -> GameAccess {
        let store = target.store();
        if self.demo || store == Store::Local {
            return GameAccess::Ready;
        }
        let owners = self.rt.owners(target);
        let preferred = self.rt.preferred_owner(target);
        let (mut checking, mut signed, mut offline, mut retry, mut other) =
            (false, false, false, false, false);
        let mut observe = |slot: u64, linked: bool, online: bool, pending: bool, loaded: bool| {
            let owns = owners.contains(&slot);
            if !owns && !owners.is_empty() {
                return false;
            }
            checking |= pending;
            signed |= online;
            offline |= linked && !online;
            retry |= online && !loaded;
            if online && owns && loaded && !pending {
                // Multiple confirmed owners use the normal chooser on click.
                // A sole early responder cannot displace a saved preference.
                if preferred == Some(slot) || preferred.is_none() && owners.len() > 1 {
                    return true;
                }
                other = true;
            }
            false
        };
        let ready = match store {
            Store::Steam => self.rt.all_steam().any(|s| {
                let online = s.connected() && s.session.is_some();
                observe(
                    s.generation,
                    s.id.is_some(),
                    online,
                    s.busy || online && s.waiting_for_pics(),
                    s.grant_catalog_ready(),
                )
            }),
            Store::Epic => self.rt.all_epic().any(|e| {
                observe(
                    e.generation,
                    !e.id.is_empty(),
                    e.session.is_some() && !e.id.is_empty(),
                    e.busy || e.pending_catalog && !owners.contains(&e.generation),
                    e.grant_catalog_ready() || installed && e.can_wait_for_renewal(),
                )
            }),
            Store::Local => unreachable!(),
        };
        if ready {
            GameAccess::Ready
        } else if other {
            GameAccess::Owner
        } else if checking {
            GameAccess::Checking
        } else if !signed || offline {
            GameAccess::SignIn(store)
        } else if retry {
            GameAccess::Retry
        } else {
            GameAccess::Missing(store)
        }
    }

    // The scan checks the executable off the UI thread. Never infer damage
    // from a game title, a different copy, or an unfinished installation.
    pub(crate) fn damaged_store_copy(&self, game: &Game) -> bool {
        game.owned
            && game.installed()
            && game.sources.first().is_some_and(|s| {
                matches!(s.target, Target::Steam(_) | Target::Epic(_))
                    && s.dir.is_absolute()
                    && self.needs_repair(s)
            })
    }

    fn repair_ticket(&self, game: &Game, selected: &Launch) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        (
            self.rt.profile_key,
            self.rt.session,
            self.rt.revision,
            &game.uid,
            &selected.target,
            &selected.dir,
            self.rt.preferred_owner(&selected.target),
        )
            .hash(&mut h);
        match selected.target {
            Target::Steam(_) => {
                for owner in self.rt.all_steam() {
                    (
                        owner.id,
                        owner.generation,
                        owner.session.as_ref().map(std::sync::Arc::as_ptr),
                        owner.games.as_ref().map(std::sync::Arc::as_ptr),
                    )
                        .hash(&mut h);
                }
            }
            Target::Epic(_) => {
                for owner in self.rt.all_epic() {
                    (
                        &owner.id,
                        owner.generation,
                        owner.session.as_ref().map(std::sync::Arc::as_ptr),
                        owner.library.as_ref().map(std::sync::Arc::as_ptr),
                    )
                        .hash(&mut h);
                }
            }
            _ => unreachable!(),
        }
        h.finish()
    }

    pub(crate) fn current_repair(&self, i: usize, ticket: u64) -> bool {
        !self.demo
            && !self.rt.loading
            && self.rt.selected_profile_key() == self.rt.profile_key
            && self.games.get(i).is_some_and(|g| {
                self.visible(g)
                    && !self.game_in_use(g)
                    && !self.rt.starting.contains(&g.uid)
                    && self.transfer_for(g).is_none()
                    && self.game_access(g) == GameAccess::Repair(ticket)
            })
    }

    pub(crate) fn game_access(&self, game: &Game) -> GameAccess {
        let Some((selected, rest)) = game.sources.split_first() else {
            return GameAccess::Ready;
        };
        let access = if game.installed() && !self.damaged_store_copy(game) {
            self.installed_source_access(selected)
        } else {
            self.source_access(&selected.target)
        };
        if access == GameAccess::Ready && self.damaged_store_copy(game) {
            return GameAccess::Repair(self.repair_ticket(game, selected));
        }
        if !matches!(access, GameAccess::Ready | GameAccess::Owner)
            && rest.iter().any(|s| {
                matches!(
                    self.installed_source_access(s),
                    GameAccess::Ready | GameAccess::Owner
                )
            })
        {
            return GameAccess::Source;
        }
        access
    }

    fn access_offer(&self, i: usize, access: GameAccess) -> bool {
        matches!(access, GameAccess::Missing(store)
            if self.on_store_product(i) && self.region.includes(store))
    }

    pub(crate) fn game_access_action(&self, i: usize, access: GameAccess) -> Option<A> {
        if matches!(
            access,
            GameAccess::Source | GameAccess::Owner | GameAccess::Repair(_)
        ) && self.needs_choice(i)
        {
            return Some(A::Show(D::Choose(i, true)));
        }
        Some(match access {
            GameAccess::Checking | GameAccess::Ready => return None,
            GameAccess::Repair(ticket) => A::Ui(Cmd::RepairCopy(i, ticket)),
            GameAccess::Missing(_) if self.access_offer(i, access) => self.product(i),
            // Only the explicit desktop sign-in button skips confirmation.
            // Play, install and controller actions keep the account prompt.
            GameAccess::SignIn(Store::Epic)
                if !self.rt.couch.active
                    && !self.rt.egs.waiting
                    && !self.rt.egs.busy
                    && self.games[i].sources.len() == 1
                    && !self.needs_choice(i) =>
            {
                A::Ui(Cmd::EpicAccount)
            }
            GameAccess::SignIn(store) | GameAccess::Missing(store) => A::Show(D::Connect(store)),
            GameAccess::Retry => A::Ui(Cmd::Sync),
            GameAccess::Owner => A::Ui(Cmd::SelectOwner(i)),
            GameAccess::Source => A::Show(D::Sources(i)),
        })
    }

    pub(super) fn actions(&self, i: usize, x: f32, y: f32, wide: bool, cx: &mut Cx) -> Div {
        let g = &self.games[i];
        let playing = self.is_playing(g);
        let details = self.page == P::Game(i);
        let starting = self.rt.starting.contains(&g.uid);
        let committed = starting && !self.rt.pending.contains_key(&g.uid);
        let h = if wide { 49. } else { 43. };
        let w = if wide { 150. } else { 132. };
        let transfer = self.transfer_for(g);
        let access = if g.owned && !playing && !starting && transfer.is_none() {
            self.game_access(g)
        } else {
            GameAccess::Ready
        };
        let offer = self.access_offer(i, access);
        let steam_play = !playing
            && !starting
            && transfer.is_none()
            && matches!(access, GameAccess::Checking | GameAccess::Ready)
            && self.can_wait_for_steam(g);
        let (symbol, caption) = if committed
            || self
                .agreement
                .as_ref()
                .is_some_and(|d| d.checking_game(&g.uid))
        {
            ("play", "Запуск…")
        } else if starting {
            ("x", "Отменить")
        } else if playing && details {
            ("game", "В игре")
        } else if playing {
            ("info", "Об игре")
        } else if let Some(index) = transfer {
            let t = &self.rt.transfers[index];
            let (title, icon) = self.rt.transfer_command(t);
            (icon, title)
        } else if !g.owned || offer {
            (
                "bag",
                if self.waiting_for_store(i) {
                    "Проверка…"
                } else if self.product_prices(i).iter().any(|p| p.1 == "Бесплатно") {
                    "Получить"
                } else {
                    "Купить"
                },
            )
        } else {
            match access {
                GameAccess::Checking if steam_play => ("play", "Играть"),
                GameAccess::Checking => ("clock", "Проверка…"),
                GameAccess::SignIn(store) => (store.icon(), "Войти"),
                GameAccess::Retry => ("cloud", "Обновить"),
                GameAccess::Missing(_) | GameAccess::Owner => ("lock", "Аккаунт"),
                GameAccess::Source => ("gear", "Источник"),
                GameAccess::Repair(_) => ("check", "Проверить файлы"),
                GameAccess::Ready if g.installed() && g.sources.first().is_some_and(|s| {
                    crate::library::discovery::xbox_launcher(&s.target)
                }) => ("play", "Открыть"),
                GameAccess::Ready if g.installed() => ("play", "Играть"),
                GameAccess::Ready => ("download", "Установить"),
            }
        };
        let multi = !playing
            && !starting
            && access == GameAccess::Ready
            && (details || !g.installed())
            && g.sources
                .first()
                .is_some_and(|s| self.rt.owners(&s.target).len() > 1);
        let repair = matches!(access, GameAccess::Repair(_));
        let play = rect(0., 0., w, h)
            .when(multi, |s| s.pr(px(24.)))
            .rounded_full()
            .bg(rgb(0xfafafa))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .when(!repair, |el| el.child(icon(symbol, 19., BG)))
            .child(font(
                caption,
                match (wide, repair) {
                    (true, false) => 17.,
                    (false, true) => 13.,
                    _ => 15.,
                },
                BOLD,
                BG,
            ));
        if !g.owned {
            if self.waiting_for_store(i) {
                return rect(x, y, w, h).child(play.opacity(0.7));
            }
            return rect(x, y, w, h).child(
                click("buy-product", play, self.product(i), cx).hover(|s| s.bg(rgb(0xdedede))),
            );
        }
        rect(x, y, w + h * 2. + 28., h)
            .child(if committed {
                play.opacity(0.75).into_any_element()
            } else if starting {
                let uid = g.uid.clone();
                let serial = self.rt.pending[&uid];
                bound_click(
                    "cancel-launch",
                    play,
                    A::Ui(Cmd::Game(i, GameAction::Cancel)),
                    cx,
                    None,
                    move |app| {
                        if app.rt.pending.get(&uid) != Some(&serial) {
                            return None;
                        }
                        let index = app.games.iter().position(|g| g.uid == uid)?;
                        Some(A::Ui(Cmd::Game(index, GameAction::Cancel)))
                    },
                )
                .hover(|s| s.bg(rgb(0xdddddd)))
                .into_any_element()
            } else if playing && details {
                play.bg(rgb(GREEN)).into_any_element()
            } else if steam_play {
                let request = self.steam_play_request(g);
                bound_click("play", play, A::Run(i), cx, None, move |app| {
                    request.action(app)
                })
                .hover(|el| el.bg(rgb(0xdedede)))
                .into_any_element()
            } else if transfer.is_none()
                && (access == GameAccess::Checking || offer && self.waiting_for_store(i))
            {
                play.opacity(0.7).into_any_element()
            } else {
                let action = if let Some(index) = transfer.filter(|_| !playing) {
                    A::Ui(Cmd::Transfer(self.rt.transfer_key(index)))
                } else if playing {
                    A::Ui(Cmd::Open(i, self.studio.hero))
                } else {
                    self.game_access_action(i, access).unwrap_or(A::Run(i))
                };
                let id = match action {
                    A::Ui(Cmd::RepairCopy(_, ticket)) => format!("repair-{i}-{ticket}").into(),
                    A::Ui(Cmd::EpicAccount) => format!("epic-sign-in-{i}").into(),
                    _ => SharedString::from("play"),
                };
                click(id, play, action, cx)
                    .hover(|el| el.bg(rgb(0xdedede)))
                    .into_any_element()
            })
            .when(multi, |e| {
                e.child(
                    click(
                        "change-owner",
                        rect(w - 36., 4., 32., h - 8.).rounded_full().child(glyph(
                            8.,
                            (h - 8.) / 2.,
                            "down",
                            16.,
                            BG,
                        )),
                        A::Ui(Cmd::SelectOwner(i)),
                        cx,
                    )
                    .hover(|s| s.bg(rgba(0x00000014))),
                )
            })
            .child(round(
                "fav",
                w + 12.,
                0.,
                h,
                if g.favorite { "heart_on" } else { "heart" },
                A::Favorite(i),
                cx,
            ))
            .child(round(
                "manage",
                w + h + 23.,
                0.,
                h,
                "more",
                A::Show(D::Manage(i)),
                cx,
            ))
    }
    pub(crate) fn hero_status(&self, game: &Game) -> &'static str {
        if let Some(stage) = self.rt.steam_launch_status(&game.uid) {
            stage
        } else if self.is_playing(game) {
            "ВЫ СЕЙЧАС В ИГРЕ"
        } else if self.rt.starting.contains(&game.uid) {
            "ИГРА ЗАПУСКАЕТСЯ"
        } else if let Some(index) = self.transfer_for(game) {
            if self.rt.transfers[index].phase == library::downloads::Phase::Update {
                "ДОСТУПНО ОБНОВЛЕНИЕ"
            } else {
                "В ЗАГРУЗКАХ"
            }
        } else {
            match self.game_access(game) {
                GameAccess::Checking if self.can_wait_for_steam(game) => "ПРОДОЛЖИТЬ ИГРУ",
                GameAccess::Checking => "ПРОВЕРЯЕМ ЛИЦЕНЗИЮ",
                GameAccess::SignIn(_) => "ТРЕБУЕТСЯ ВХОД",
                GameAccess::Retry => "НЕ УДАЛОСЬ ПРОВЕРИТЬ ЛИЦЕНЗИЮ",
                GameAccess::Missing(_) => "НУЖНА ЛИЦЕНЗИЯ",
                GameAccess::Source => "ВЫБЕРИТЕ ИСТОЧНИК",
                GameAccess::Owner => "ВЫБЕРИТЕ АККАУНТ",
                GameAccess::Repair(_) => "ФАЙЛ ЗАПУСКА НЕ НАЙДЕН",
                GameAccess::Ready if game.installed() => "ПРОДОЛЖИТЬ ИГРУ",
                GameAccess::Ready => "В БИБЛИОТЕКЕ",
            }
        }
    }

    fn hero(&self, id: usize, w: f32, hh: f32, stats: f32, cx: &mut Cx) -> Div {
        let g = &self.games[id];
        let pad = self.studio.pad;
        let full = w + 2. * pad;
        let x = pad + 9.;
        let action = A::Ui(Cmd::Open(id, self.studio.hero));
        let wide = w >= 840.;
        let ay = hh * 0.742;
        let lift = if self.motion {
            self.scroll.min(hh) * 0.14
        } else {
            0.
        };
        let ay = ay + lift;
        let mut back = rect(-pad, lift, full, hh);
        if !self.sharing_banner() {
            let top = self.studio.inset[1];
            back = back.child(scene(g, full, hh + top).top(px(-top)));
            if let Some((game, t)) = self.studio.banner.and_then(|(old, t)| {
                self.games
                    .get(old)
                    .filter(|g| self.visible(g))
                    .map(|game| (game, t))
            }) {
                back = back.child(
                    scene(game, full, hh + top)
                        .top(px(-top))
                        .opacity(1. - motion::smooth(t)),
                );
            }
        }
        let reveal = self.studio.banner.map_or(1., |(_, t)| motion::smooth(t));
        let info = rect(
            x + (1. - reveal) * self.studio.banner_dir * 10.,
            hh * 0.627,
            w - 20.,
            25.,
        )
        .opacity(reveal)
        .flex()
        .items_center()
        .gap(px(10.))
        .child(icon(g.store.icon(), 18., WHITE))
        .child(font(g.store.label(), 15., MED, WHITE))
        .when(g.time > 0, |d| {
            d.child(font("·", 16., MED, SOFT))
                .child(font(duration(g.time), 15., MED, WHITE))
        })
        .when(!self.is_playing(g) && !g.last.is_empty(), |d| {
            d.child(font("·", 16., MED, SOFT))
                .child(font(g.last_played_label(), 15., REG, SOFT))
        });
        // Logo ink says nothing about the brightness behind the status label.
        let status_y = (hh * 0.29).max(85.);
        let cap = art::dark_logo(g.library_art(Logo));
        let status = div()
            .absolute()
            .left(px(x - if cap { 11. } else { 0. }))
            .top(px(status_y - 13.))
            .h(px(26.))
            .flex()
            .items_center()
            .when(cap, |d| d.px(px(11.)).rounded(px(8.)).bg(rgba(0x101114bb)))
            .child(font(
                self.hero_status(g),
                13.,
                BOLD,
                if self.is_playing(g) { GREEN } else { 0xf6f6f7 },
            ));
        back = back
            .child(status)
            .child(self.rotating_logo(g, x, hh * 0.353, w * 0.37, hh * 0.215))
            .child(info);
        let clock = rect(9., lift + (hh * 0.085).clamp(23., 35.), 344., 31.)
            .flex()
            .items_center()
            .gap(px(9.))
            .child(font(self.week_time(), 17., BOLD, WHITE))
            .child(font("за последние 14 дней", 14.5, REG, 0xd4d3d4))
            .child(icon("right", 15., MUTED));
        let mut d = rect(0., 0., w, hh)
            .child(context::contextual(
                click("feature", back, action, cx),
                id,
                cx,
            ))
            .child(
                click("week-link", clock, A::ScrollTo(stats - 32.), cx).hover(|s| s.opacity(0.78)),
            )
            .child(self.actions(id, 9., ay, wide, cx));
        let people = self.players(g).collect::<Vec<_>>();
        if let Some(t) = self.active_transfer(g) {
            let left = if wide { 320. } else { 283. };
            d = d.child(self.inline_progress(t, left, ay, (w - left).clamp(110., 300.)));
        } else if !people.is_empty() {
            let names = match people.as_slice() {
                [a] => format!("{} в игре", self.rt.contacts[*a].name),
                [a, b] => format!(
                    "{} и {} в игре",
                    self.rt.contacts[*a].name, self.rt.contacts[*b].name
                ),
                _ => format!("Друзья в игре  ·  {}", people.len()),
            };
            let names = if names.chars().count() > 26 || !wide {
                format!("Друзья в игре  ·  {}", people.len())
            } else {
                names
            };
            let span = (w - 290.).min(365.);
            let group = rect(w - span, ay, span, if wide { 49. } else { 43. })
                .flex()
                .items_center()
                .justify_end()
                .child(
                    row()
                        .rounded_full()
                        .border_1()
                        .border_color(rgba(0xffffff1c))
                        .bg(rgba(0x161618b8))
                        .pl(px(6.))
                        .pr(px(12.))
                        .py(px(5.))
                        .gap(px(9.))
                        .child(
                            self.stack(&people, if wide { 36. } else { 30. })
                                .flex_none(),
                        )
                        .child(font(names, 14., MED, WHITE).truncate())
                        .child(icon("right", 16., SOFT)),
                );
            d = d.child(click("playing", group, action, cx).hover(|s| s.opacity(0.84)));
        }
        d
    }
    pub(super) fn home_pick_reason(&self, game: &Game) -> String {
        let reason = if self.players(game).next().is_some() {
            "сейчас играют друзья"
        } else if game.available(None, true) && game.time == 0 {
            "уже установлена, можно попробовать"
        } else if game.favorite {
            "из вашего избранного"
        } else if game.available(None, true) {
            "уже установлена"
        } else if game.time == 0 {
            "вы ещё не играли"
        } else {
            "из вашей библиотеки"
        };
        format!("{} · {reason}", game.title)
    }

    fn home_strip(
        &self,
        mut d: Div,
        ids: &[usize],
        w: f32,
        h: f32,
        top: f32,
        picks: f32,
        cx: &mut Cx,
    ) -> Div {
        let tab = self.studio.home_tab;
        let (cols, cw, gap) = grid(w, h);
        let ch = tile_height(w, h);
        let compact = w < 795.;
        let tiny = w < 655.;
        let mut left = 0.;
        let selected = self.slide % ids.len().max(1);
        for (i, (kind, title)) in [
            (HomeTab::Recent, "Недавние"),
            (HomeTab::Loved, "Любимое"),
            (HomeTab::Friends, "С друзьями"),
        ]
        .into_iter()
        .enumerate()
        {
            let tw = if compact {
                [102., 99., 110.][i]
            } else {
                [128., 119., 145.][i]
            };
            let active = tab == kind;
            let name = rect(left, top - 65., tw - 5., 42.).child(label(
                0.,
                21.,
                tw - 5.,
                title,
                if compact { 16. } else { 20. },
                if active { BOLD } else { MED },
                if active { WHITE } else { 0x9d9d9d },
            ));
            d = d.child(
                click(format!("home-tab-{i}"), name, A::HomeTab(kind), cx)
                    .hover(|s| s.opacity(0.76)),
            );
            left += tw;
        }
        let shuffle = if tiny { 40. } else { 178. };
        let chooser = rect(w - shuffle, top - 64., shuffle, 39.)
            .rounded_full()
            .bg(rgba(0xffffff11))
            .border_1()
            .border_color(rgba(0xffffff14))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(9.))
            .child(icon("shuffle", 16., WHITE))
            .when(!tiny, |s| s.child(font("Подобрать игру", 14.5, MED, WHITE)));
        d = d.child(
            click("choose-game", chooser, A::ChooseGame(picks - 38.), cx)
                .hover(|s| s.bg(rgb(HOVER))),
        );
        if ids.is_empty() {
            let message = if tab == HomeTab::Friends {
                "Сейчас друзья не играют в игры из вашей библиотеки"
            } else {
                "Добавьте игры в избранное или запустите игру из библиотеки"
            };
            return d.child(label(0., top + 35., w, message, 16., REG, SOFT));
        }
        let first = first_card(selected, cols, ids.len());
        if ids.len() > cols {
            let last = ids.len() - cols;
            let prev = if first % cols == 0 {
                first.saturating_sub(cols)
            } else {
                first - first % cols
            };
            for (right, name, idx) in [
                (false, "left", prev),
                (true, "right", (first + cols).min(ids.len() - 1)),
            ] {
                let x = w - shuffle - if right { 54. } else { 99. };
                if (right && first < last) || (!right && first > 0) {
                    d = d.child(round(
                        format!("home-{name}"),
                        x,
                        top - 64.,
                        39.,
                        name,
                        A::Slide(idx),
                        cx,
                    ));
                } else {
                    d = d.child(
                        rect(x, top - 64., 39., 39.)
                            .rounded_full()
                            .bg(rgba(0xffffff08))
                            .child(glyph(11., 19.5, name, 17., 0x646464)),
                    );
                }
            }
        }
        let cursor = (first as f32 + self.studio.home_motion.offset)
            .clamp(0., ids.len().saturating_sub(cols) as f32);
        let t = motion::smooth(self.studio.tab_enter);
        let mut strip = rect(-10., top - 10. + (1. - t) * 7., w + 20., ch + 62.)
            .overflow_hidden()
            .opacity(t);
        let seconds = if self.motion {
            self.start.elapsed().as_secs_f32()
        } else {
            0.
        };
        strip = strip.child(focus_rim(
            (selected as f32 + self.studio.rim - cursor) * (cw + gap) + 10.,
            cw,
            ch,
            seconds,
        ));
        for (n, &i) in ids
            .iter()
            .enumerate()
            .take(cursor.ceil() as usize + cols)
            .skip(cursor.floor() as usize)
        {
            let g = &self.games[i];
            let hot = n == selected;
            let x = (n as f32 - cursor) * (cw + gap) + 10.;
            let key = 1000 + i as u64;
            let mut tile = rect(0., 0., cw, ch)
                .rounded(px(12.))
                .bg(rgb(PANEL))
                .overflow_hidden()
                .child(self.spotlight_thumbnail(key, g, cw, ch, 12.))
                .child(cover_outline(cw, ch, 12.));
            if !g.available(None, true) {
                tile = tile.child(
                    rect(cw - 33., ch - 33., 26., 26.)
                        .rounded_full()
                        .bg(rgba(0x121212bf))
                        .child(glyph(6., 13., "download", 14., WHITE)),
                );
            }
            let caption = if let Some(stage) = self.rt.steam_launch_status(&g.uid) {
                stage.to_owned()
            } else if self.is_playing(g) {
                "Сейчас в игре".into()
            } else {
                match tab {
                    HomeTab::Recent if g.last.is_empty() => duration(g.time),
                    HomeTab::Recent => g.last_played_label(),
                    HomeTab::Loved => {
                        if g.favorite {
                            "В избранном".to_string()
                        } else {
                            format!("{} всего", duration(g.time))
                        }
                    }
                    HomeTab::Friends => format!("В игре  ·  {}", self.players(g).count()),
                }
            };
            let card = rect(x, 10., cw, ch + 42.)
                .child(tile)
                .child(glyph(2., ch + 24., g.store.icon(), 15., 0xb6b6b6))
                .child(label(23., ch + 24., cw - 24., caption, 13.5, REG, SOFT));
            let action = if hot {
                A::Ui(Cmd::Open(i, self.studio.hero))
            } else {
                A::Slide(n)
            };
            let button = click(format!("home-card-{n}"), card, action, cx).on_hover(
                cx.listener(move |app, inside: &bool, _, cx| app.hover_title(key, *inside, cx)),
            );
            strip = strip.child(context::contextual(button, i, cx));
        }
        d.child(strip)
    }
    pub(super) fn home(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let [_, _, _, hh] = hero_bounds(w, h, 0.);
        let top = hh + shelf_gap(h);
        let stats = top + tile_height(w, h) + 94.;
        let (mut d, stats) = self.giveaways(rect(0., 0., w, h), w, stats, cx);
        let picks = stats + 176.;
        if !self.games.iter().any(|g| self.public_game(g)) {
            return (d.child(panel(0.,0.,w,hh,18.).child(label(40.,hh*0.32,w-80.,"В библиотеке пока нет игр",29.,BOLD,WHITE))
            .child(label(40.,hh*0.48,w-80.,"Добавьте игру из файла или обновите библиотеку после установки Steam или Epic Games.",16.,REG,SOFT))
            .child(btn("empty-library",40.,hh*0.65,205.,46.,"В библиотеку","library",A::Go(P::Games),cx))),h);
        }
        let computed;
        let ids = if let Some(row) = &self.rt.home_frame {
            row
        } else {
            computed = self.home_ids(self.studio.home_tab, library::now());
            &computed
        };
        let current = ids
            .get(self.slide % ids.len().max(1))
            .copied()
            .unwrap_or_else(|| self.current());
        if self.scroll < hh {
            d = d.child(self.hero(current, w, hh, stats, cx));
        }
        d = self.home_strip(d, ids, w, h, top, picks, cx);
        if stats < self.scroll + h + 30. {
            d = d
                .child(label(0., stats, w - 196., "Статистика", 23., BOLD, WHITE))
                .child(
                    click(
                        "stats-full",
                        rect(w - 177., stats - 19., 177., 38.)
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .child(font("Подробнее", 15., MED, SOFT))
                            .child(icon("arrow", 17., SOFT)),
                        A::Go(P::Stats),
                        cx,
                    )
                    .hover(|s| s.opacity(0.75)),
                )
                .child(
                    panel(0., stats + 33., w, 99., 16.)
                        .child(self.summary(w - 16., 99., cx).left(px(8.))),
                );
        }
        let (d, y) = self.picks(d, w, h, picks, cx);
        self.activity_rows(d, w, h, y, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    fn game(id: u32, title: &str) -> Game {
        let mut game = Game::new("custom", title, Store::Steam, (0, 0), 0, '-', "", None, 0);
        game.steam = id;
        game.uid = format!("steam:{id}");
        game
    }

    #[gpui::test]
    fn missing_steam_executable_requires_a_current_explicit_repair(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            a.rt = crate::runtime::Runtime::default();
            let _rx = a.rt.steam.test_update_catalog(42, 1);
            let owner = a.rt.steam.id.unwrap();
            let mut other = crate::accounts::Steam::default();
            let _other = other.test_update_catalog(42, 1);
            other.id = Some(owner + 1);
            other.generation += 1;
            a.rt.accounts.steam.push(other);
            a.rt.accounts.invalidate_owners();
            let mut copy = game(42, "Test");
            let target = Target::Steam(42);
            let dir = std::path::PathBuf::from("D:/Games/Test");
            library::attach(
                &mut copy,
                Launch {
                    target: target.clone(),
                    dir: dir.clone(),
                    bytes: 42,
                },
            );
            let report = |damaged: bool| library::Report {
                user: owner,
                profile_key: owner,
                games: vec![copy.clone()],
                repair: damaged
                    .then(|| (target.clone(), dir.clone()))
                    .into_iter()
                    .collect(),
                ..Default::default()
            };
            let action = |a: &Launcher| {
                let access = a.game_access(&a.games[0]);
                let Some(A::Ui(cmd @ Cmd::RepairCopy(0, _))) = a.game_access_action(0, access)
                else {
                    panic!("expected repair for the selected Steam copy")
                };
                cmd
            };
            a.apply_report(report(true));
            assert_eq!(a.rt.owners(&target).len(), 2);
            assert!(a.rt.preferred_owner(&target).is_none());
            assert_eq!(a.hero_status(&a.games[0]), "ФАЙЛ ЗАПУСКА НЕ НАЙДЕН");
            let old = action(a);
            assert!(a.rt.accounts.pending_install.is_none());
            assert!(a.rt.transfers.is_empty() && a.agreement.is_none());
            a.apply_report(report(true));
            a.command(old, cx);
            assert!(a.rt.accounts.pending_install.is_none());
            let old = action(a);
            a.rt.steam.session = Some(std::sync::Arc::new("new fixture".into()));
            a.command(old, cx);
            assert!(a.rt.accounts.pending_install.is_none());
            let old = action(a);
            a.games[0].sources[0].dir = "D:/Other".into();
            assert_eq!(a.game_access(&a.games[0]), GameAccess::Ready);
            a.rt.repair.insert((target.clone(), "D:/Other".into()));
            a.command(old, cx);
            assert!(a.rt.accounts.pending_install.is_none());
            a.games[0].sources[0].dir = dir.clone();
            a.rt.steam.licenses_changing = true;
            a.rt.accounts.steam[0].licenses_changing = true;
            assert_eq!(a.game_access(&a.games[0]), GameAccess::Checking);
            a.command(old, cx);
            assert!(a.rt.accounts.pending_install.is_none());
            a.rt.steam.licenses_changing = false;
            a.rt.accounts.steam[0].licenses_changing = false;
            a.command(Cmd::Repair(0), cx);
            assert!(a.rt.accounts.pending_install.is_none());

            // Both owners are eligible. The explicit action must stop at their chooser.
            let valid = action(a);
            a.command(valid, cx);
            assert!(a.popup == D::Owners(0));
            let (request, source) = a.rt.accounts.pending_install.take().unwrap();
            assert!(matches!(request, crate::install::Request::Repair(_)));
            assert_eq!(source.target, target);
            assert_eq!(source.dir, dir);
            assert!(a.rt.transfers.is_empty() && a.agreement.is_none());
            a.apply_report(report(false));
            assert!(!a.damaged_store_copy(&a.games[0]));
            assert_eq!(a.game_access(&a.games[0]), GameAccess::Ready);
            a.command(valid, cx);
            assert!(a.rt.accounts.pending_install.is_none());
        });
    }

    #[gpui::test]
    fn installed_store_actions_follow_live_grants_and_alternate_sources(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.demo = false;
            a.rt = crate::runtime::Runtime::default();
            a.games = vec![game(42, "Test")];
            library::attach(
                &mut a.games[0],
                Launch {
                    target: Target::Steam(42),
                    dir: "D:/Games/Test".into(),
                    bytes: 42,
                },
            );
            let access = |a: &Launcher| a.game_access(&a.games[0]);
            assert_eq!(access(a), GameAccess::SignIn(Store::Steam));
            assert!(matches!(
                a.game_access_action(0, access(a)),
                Some(A::Show(D::Connect(Store::Steam)))
            ));
            a.rt.steam.busy = true;
            assert_eq!(access(a), GameAccess::Checking);
            assert!(a.game_access_action(0, access(a)).is_none());
            a.rt.steam.busy = false;
            let _rx = a.rt.steam.test_update_catalog(7, 1);
            a.rt.accounts.invalidate_owners();
            assert_eq!(access(a), GameAccess::Missing(Store::Steam));
            let mut other = crate::accounts::Steam::default();
            other.id = Some(76561198000000008);
            a.rt.accounts.steam.push(other);
            a.rt.accounts.invalidate_owners();
            assert_eq!(access(a), GameAccess::SignIn(Store::Steam));
            a.rt.accounts.steam.clear();
            a.rt.steam.games = None;
            a.rt.steam.error = Some("Offline");
            a.rt.accounts.invalidate_owners();
            assert_eq!(access(a), GameAccess::Retry);
            let _rx = a.rt.steam.test_update_catalog(42, 1);
            a.rt.steam.error = None;
            a.rt.accounts.invalidate_owners();
            assert_eq!(access(a), GameAccess::Ready);
            let mut pending = crate::accounts::Steam::default();
            pending.generation = a.rt.steam.generation + 1;
            pending.id = Some(76561198000000008);
            pending.busy = true;
            a.rt.accounts.steam.push(pending);
            a.rt.accounts.invalidate_owners();
            assert_eq!(access(a), GameAccess::Owner);
            a.rt.accounts.chosen = Some((Target::Steam(42), a.rt.steam.generation));
            assert_eq!(access(a), GameAccess::Ready);
            a.rt.accounts.chosen = None;
            a.rt.accounts.steam.clear();
            a.rt.accounts.invalidate_owners();
            a.rt.steam.licenses_changing = true;
            assert_eq!(access(a), GameAccess::Checking);
            a.rt.steam.session = None;
            assert_eq!(access(a), GameAccess::SignIn(Store::Steam));
            a.games[0].sources.push(Launch {
                target: Target::Xbox("test".into()),
                dir: "D:/XboxGames/Test".into(),
                bytes: 10,
            });
            assert_eq!(access(a), GameAccess::Source);
            assert!(matches!(
                a.game_access_action(0, access(a)),
                Some(A::Show(D::Sources(0)))
            ));
            library::select(&mut a.games[0], 1);
            assert_eq!(access(a), GameAccess::Ready);
        });
    }

    #[gpui::test]
    fn home_picks_use_public_library_and_favor_related_unplayed_games(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.games = vec![
                game(1, "Favorite"),
                game(2, "Summit"),
                game(3, "Other"),
                game(4, "Summit Deluxe Edition"),
                game(5, "Hidden"),
                game(6, "Private"),
                game(7, "Store"),
                game(8, "Private Complete Edition"),
            ];
            a.games[0].favorite = true;
            a.games[0].time = 60_000;
            a.games[0].tags = vec![1663, 1774];
            a.games[1].tags = a.games[0].tags.clone();
            a.games[6].owned = false;
            a.games[6].tags = vec![1663];
            a.rt.prefs.hidden.insert("steam:5".into());
            a.rt.prefs.private.insert("steam:6".into());
            a.refresh_hidden();
            assert_eq!(a.recommendations(0), [1, 0, 2]);
            assert_eq!(a.recommendations(1), [1, 0]);
            a.games[1].owned = false;
            assert_eq!(a.recommendations(1), [0]);
        });
    }

    #[gpui::test]
    fn picker_scrolls_to_fresh_cards_only_when_they_are_visible(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.games = (1..=16).map(|id| game(id, &format!("Game {id}"))).collect();
            a.motion = false;
            a.limit = 1400.;
            let _ = a.picks(div(), 880., 660., 920., cx);
            assert!(a.rt.curation.borrow().history.is_empty());
            for (step, action) in [A::ChooseGame(882.), A::ChooseGame(882.), A::Suggest]
                .into_iter()
                .enumerate()
            {
                a.act(action, cx);
                assert_eq!(a.scroll, 882.);
                let _ = a.picks(div(), 880., 660., 920., cx);
                let history = a.rt.curation.borrow().history.clone();
                assert_eq!(history.len(), 5 * (step + 1));
                let _ = a.picks(div(), 880., 660., 920., cx);
                assert_eq!(a.rt.curation.borrow().history, history);
            }
        });
    }
}
