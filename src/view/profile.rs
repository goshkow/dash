use super::*;
use crate::profile::{Step, CANCEL_NAME, EDIT_NAME, REVIEW_NAME, SAVE_NAME};
use dash_cm::wardrobe::Slot;

mod editor;
mod epic;
mod showcases;
mod visitor;
mod wardrobe;

pub(super) use visitor::{profile_back, BACK_SPACE};

fn action(id: u8) -> A {
    A::Ui(Cmd::ProfileAction(id))
}

const HERO_TOP: f32 = 111.;

const DASH_HERO_HEIGHT: f32 = 270.;

impl Launcher {
    pub(super) fn release_profile_pictures(&mut self, w: &mut Window, cx: &mut Cx) {
        self.rt.decorations.showcase_motion = false;
        self.play_profile_media(false, cx);
        wardrobe::clear_pictures(true, false, w, cx);
    }

    pub(crate) fn update_profile_motion(&mut self, w: &mut Window, cx: &mut Cx) {
        wardrobe::begin_picture_frame(w, cx);
        let profile_page = matches!(self.page, P::Showcase | P::SteamProfile);
        let animate = profile_page
            && w.is_window_active()
            && self.motion
            && !cx.reduce_motion()
            && !self.rt.couch.active;
        self.rt.decorations.showcase_motion = animate && self.popup == D::None;
        let visible = if animate && self.popup == D::SteamMini {
            true
        } else if animate && self.popup == D::None {
            let size = w.viewport_size();
            let mut width = f32::from(size.width);
            let mut height = f32::from(size.height);
            if self.rt.prefs.top_nav {
                height -= TOP_NAV;
            } else {
                width -= sidebar_width(width);
            }
            let (y, h) = if self
                .wardrobe_state()
                .is_some_and(|s| s.slot == Slot::MiniProfile)
            {
                let inner = width - 2. * page_padding(width);
                (wardrobe::PREVIEW_TOP, wardrobe::card_size(inner, true).1)
            } else if self.uses_steam_wallpaper() {
                // The wallpaper stays anchored to the viewport while the columns scroll.
                (self.scroll, height)
            } else {
                (HERO_TOP, DASH_HERO_HEIGHT)
            };
            width > 0. && height > 0. && self.scroll < y + h && self.scroll + height > y
        } else {
            false
        };
        self.play_profile_media(visible, cx);
        if !visible {
            // The outgoing page is drawn until its transition ends. Retain
            // stills until then to avoid requesting them on every frame.
            let leaving = self
                .studio
                .flight
                .is_some_and(|f| matches!(f.old, P::Showcase | P::SteamProfile));
            let clear_all = self.rt.couch.active
                || (!profile_page && !leaving && !matches!(self.popup, D::Friend(_)));
            wardrobe::clear_pictures(clear_all, self.rt.decorations.showcase_motion, w, cx);
        }
    }

    pub(super) fn steam_portrait(&self, id: u64, size: f32) -> Option<Div> {
        self.steam_portrait_with_radius(id, size, size * 0.115)
    }

    fn steam_portrait_with_radius(&self, id: u64, size: f32, size_r: f32) -> Option<Div> {
        let image = self
            .rt
            .decorations
            .get(id)
            .and_then(|info| info.avatar.as_ref())
            .or_else(|| {
                if self.rt.steam.id == Some(id) {
                    self.rt.avatar.as_ref()
                } else {
                    None
                }
            });
        let animated = self.profile_media(id, Slot::Avatar, size, size, size_r);
        if image.is_none() && animated.is_none() {
            #[cfg(feature = "previews")]
            if self.demo && self.editor_open() && Some(id) == self.rt.steam.id {
                return Some(rect(0., 0., size, size).child(picture(
                    "hollow-knight",
                    Face,
                    size,
                    size,
                    size_r,
                )));
            }
            return None;
        }
        let mut photo = rect(0., 0., size, size);
        if let Some(image) = image {
            photo = photo.child(
                art::framed(img(image.clone()), size, size, size_r)
                    .id(format!("steam-avatar-{id}")),
            );
        }
        if let Some(avatar) = animated {
            photo = photo.child(rect(0., 0., size, size).child(avatar));
        }
        let pad = size * 0.1;
        let side = size + 2. * pad;
        if let Some(frame) = self.profile_media(id, Slot::Frame, side, side, 0.) {
            photo = photo.child(rect(-pad, -pad, side, side).child(frame));
        }
        Some(photo)
    }

    pub(crate) fn on_steam_profile(&self) -> bool {
        self.page == P::SteamProfile
            || (self.page == P::Showcase && self.rt.decorations.friend.is_some())
    }

    fn profile_hero(&self, w: f32, games: &[(usize, &Game)]) -> Div {
        let compact = w < 710.;
        let h = DASH_HERO_HEIGHT;
        let side = if compact { 85. } else { 113. };
        let pad = if compact { 21. } else { 29. };
        let id = self.profile_id().unwrap_or_default();
        let info = self.rt.decorations.get(id);
        let mut hero = rect(0., HERO_TOP, w, h)
            .rounded(px(18.))
            .overflow_hidden()
            .bg(rgb(PANEL));
        if let Some(image) = self.profile_media(id, Slot::Background, w, h, 18.) {
            hero = hero.child(image);
        } else if let Some(game) = games
            .iter()
            .filter(|(_, g)| g.key != "custom")
            .max_by_key(|(_, g)| g.time)
        {
            hero = hero.child(picture(game.1.key, Small, w, h, 18.).opacity(0.7));
        }
        hero = hero
            .child(fade(w, h, 90., 0x121212ed, 0x15151544, 0.95).rounded(px(18.)))
            .child(fade(w, h, 0., 0x101010f7, 0x10101011, 0.81).rounded(px(18.)));
        let face = self.steam_portrait(id, side).unwrap_or_else(|| {
            let bg = rect(0., 0., side, side).rounded(px(14.)).bg(rgb(HOVER));
            #[cfg(feature = "previews")]
            if matches!(
                self.snapshot.as_deref(),
                Some(
                    "showcase"
                        | "compact-showcase"
                        | "profile-edit"
                        | "profile-steam"
                        | "compact-profile-steam"
                        | "profile-badges"
                        | "compact-profile-badges"
                        | "profile-games"
                        | "compact-profile-games"
                        | "profile-activity"
                        | "compact-profile-activity"
                        | "profile-reviews"
                        | "compact-profile-reviews"
                        | "profile-guides"
                        | "compact-profile-guides"
                        | "profile-guide"
                        | "compact-profile-guide"
                        | "profile-photos"
                        | "compact-profile-photos"
                        | "profile-photo"
                        | "compact-profile-photo"
                        | "profile-mini"
                )
            ) {
                return bg.child(picture("hollow-knight", Face, side, side, 14.));
            }
            if let Some(path) = self.rt.avatar.as_ref() {
                return bg.child(art::framed(img(path.clone()), side, side, 14.));
            }
            bg.flex()
                .items_center()
                .justify_center()
                .child(img("dash.svg").size(px(side * 0.55)))
        });
        let name = if !self.rt.steam.name.is_empty() {
            self.rt.steam.name.clone()
        } else {
            info.filter(|d| !d.name.is_empty())
                .map(|d| d.name.clone())
                .unwrap_or_else(|| self.name())
        };
        let level = info.and_then(|p| p.level);
        let left = pad + side + if compact { 18. } else { 28. };
        let right = if compact { 55. } else { 130. };
        let text_w = w - left - right - pad;
        hero = hero
            .child(rect(pad, 34., side, side).child(face))
            .child(label(
                left,
                47.,
                text_w,
                name,
                if compact { 22. } else { 28. },
                BOLD,
                WHITE,
            ));
        let meta = info
            .map(|d| {
                [d.real.as_str(), d.location.as_str()]
                    .into_iter()
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join("   ·   ")
            })
            .unwrap_or_default();
        let (sub, color) = if !meta.is_empty() {
            (meta, SOFT)
        } else if id != 0 {
            ("Steam".into(), SOFT)
        } else if self.rt.egs.library.is_some() {
            ("Epic Games".into(), SOFT)
        } else {
            ("DASH".into(), SOFT)
        };
        hero = hero.child(label(left, 79., text_w, sub, 14., REG, color));
        if let Some(level) = level {
            let ring = rect(w - pad - 42., 29., 42., 42.)
                .rounded_full()
                .border_2()
                .border_color(rgb(0x9bbee4))
                .bg(rgba(0x141619bb))
                .flex()
                .items_center()
                .justify_center()
                .child(font(
                    level.to_string(),
                    if level < 1000 { 15. } else { 12. },
                    MED,
                    WHITE,
                ));
            hero = hero.child(ring);
            if !compact {
                hero = hero.child(label(w - pad - 118., 50., 74., "Уровень", 14., MED, WHITE))
            }
        }
        let desc = info.map(|d| d.description.as_str()).unwrap_or_default();
        if !desc.is_empty() {
            hero = hero.child(
                super::product_page::paragraph(desc, w - pad - left, 14., 22., 2, SOFT)
                    .left(px(left))
                    .top(px(101.)),
            );
        }
        let columns = [
            ("Игры", games.len().to_string()),
            (
                "Время в играх",
                duration(games.iter().map(|(_, g)| g.time).sum()),
            ),
            (
                "Достижения",
                games
                    .iter()
                    .filter_map(|(_, g)| g.trophies)
                    .map(|p| p.0)
                    .sum::<u32>()
                    .to_string(),
            ),
            (
                "На 100%",
                games
                    .iter()
                    .filter(|(_, g)| g.trophies.is_some_and(|(n, m)| n == m && m > 0))
                    .count()
                    .to_string(),
            ),
        ];
        let col = (w - 2. * pad) / 4.;
        hero = hero.child(rect(pad, 173., w - 2. * pad, 1.).bg(rgba(0xffffff21)));
        for (n, (title, text)) in columns.into_iter().enumerate() {
            let x = pad + col * n as f32;
            hero = hero
                .child(label(
                    x,
                    200.,
                    col - 4.,
                    title,
                    if compact { 13. } else { 14. },
                    REG,
                    SOFT,
                ))
                .child(label(
                    x,
                    232.,
                    col - 4.,
                    text,
                    if compact { 17. } else { 22. },
                    BOLD,
                    WHITE,
                ));
        }
        rounded_edges(hero, w, h, 18.)
    }

    fn steam_name_panel(&self, w: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        let Some(edit) = self.name_edit() else {
            let row = rect(0., y, w, 62.)
                .rounded(px(14.))
                .bg(rgb(PANEL))
                .child(glyph(18., 31., "steam", 19., WHITE))
                .child(label(49., 31., 145., "Имя в Steam", 15., MED, WHITE))
                .child(label(
                    193.,
                    31.,
                    w - 338.,
                    self.rt.steam.name.clone(),
                    15.,
                    REG,
                    SOFT,
                ))
                .child(btn(
                    "profile-rename",
                    w - 129.,
                    12.,
                    115.,
                    38.,
                    "Изменить",
                    "",
                    action(EDIT_NAME),
                    cx,
                ));
            return (row, 62.);
        };
        let draft = edit.step == Step::Draft;
        let review = edit.step == Step::Review;
        let compact = w < 820.;
        let height = if compact { 167. } else { 124. };
        let title = match edit.step {
            Step::Draft => "Имя профиля Steam",
            Step::Review => "Подтвердите новое имя в Steam",
            Step::Sending => "Ждём подтверждения Steam",
            Step::Saved => "Steam подтвердил новое имя",
        };
        let field_w = if compact { w - 36. } else { w - 283. };
        let mut group = rect(0., y, w, height)
            .rounded(px(14.))
            .bg(rgb(PANEL))
            .child(glyph(18., 25., "steam", 18., WHITE))
            .child(label(
                48.,
                25.,
                w - 142.,
                title,
                15.,
                MED,
                if edit.step == Step::Saved {
                    GREEN
                } else {
                    WHITE
                },
            ))
            .child(
                rect(18., 46., field_w, 41.)
                    .id("profile-name-input")
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(if draft { 0x585858 } else { EDGE }))
                    .bg(rgb(BG))
                    .child(rect(13., 5., field_w - 26., 30.).child(edit.input.field(
                        "Введите новое имя",
                        draft,
                        15.,
                    )))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, e: &MouseDownEvent, _, cx| {
                            app.name_cursor(e);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            );
        let status = edit.error.clone().unwrap_or_else(|| {
            if review {
                format!(
                    "SteamID {} · {}",
                    self.rt.steam.id.unwrap_or_default(),
                    edit.original
                )
            } else {
                "Это имя увидят в играх и сообществе Steam.".into()
            }
        });
        group = group.child(label(
            18.,
            104.,
            w - 36.,
            status,
            13.,
            REG,
            if edit.error.is_some() {
                0xffaaa0
            } else {
                MUTED
            },
        ));
        let by = if compact { 119. } else { 46. };
        if edit.step != Step::Sending {
            let text = match edit.step {
                Step::Saved => "Готово",
                Step::Review => "Назад",
                _ => "Отмена",
            };
            group = group.child(btn(
                "profile-name-cancel",
                w - if draft { 252. } else { 124. },
                by,
                106.,
                41.,
                text,
                "",
                action(CANCEL_NAME),
                cx,
            ));
        }
        if draft || review {
            // Swap action order in the confirmation step so a double-click on
            // "Next" cannot also confirm the change.
            let button = rect(w - if review { 252. } else { 136. }, by, 118., 41.)
                .rounded(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(WHITE))
                .child(font(
                    if review {
                        "Сохранить"
                    } else {
                        "Далее"
                    },
                    14.,
                    BOLD,
                    BG,
                ));
            group = group.child(label(
                w - 76.,
                25.,
                64.,
                format!(
                    "{} / {}",
                    edit.input.text.chars().count(),
                    dash_cm::persona::NAME_LIMIT
                ),
                13.,
                REG,
                MUTED,
            ));
            group = if edit.changed() {
                let id = if review { SAVE_NAME } else { REVIEW_NAME };
                group.child(
                    click(format!("profile-name-{id}"), button, action(id), cx)
                        .hover(|s| s.bg(rgb(0xdddddd))),
                )
            } else {
                group.child(button.opacity(0.35))
            };
        }
        (group, height)
    }

    fn edit_profile_section(&self, mut page: Div, w: f32, mut y: f32, cx: &mut Cx) -> (Div, f32) {
        let steam = self.rt.steam.id.is_some_and(dash_cm::is_person);
        let can_edit = self.rt.steam.persona.is_some() && steam;
        if !steam && self.rt.egs.library.is_none() {
            return (
                page.child(btn(
                    "profile-link",
                    0.,
                    y,
                    210.,
                    42.,
                    "Подключить аккаунт",
                    "plus",
                    A::Show(D::Players),
                    cx,
                )),
                y + 68.,
            );
        }
        page = page
            .child(label(
                0.,
                y + 17.,
                w - 165.,
                "Настройки профиля",
                21.,
                BOLD,
                WHITE,
            ))
            .child(btn(
                "profile-refresh",
                w - 146.,
                y,
                146.,
                37.,
                "Обновить",
                "",
                action(6),
                cx,
            ));
        y += 52.;
        if can_edit {
            let (block, height) = self.steam_name_panel(w, y, cx);
            page = page.child(block);
            y += height + 12.;
        }
        if steam {
            page = page.child(self.wardrobe_entry(w, y, cx));
            y += 96.;
        }
        if self.rt.egs.library.is_some() {
            let item = rect(0., y, w, 52.)
                .rounded(px(10.))
                .bg(rgb(PANEL))
                .child(glyph(18., 26., "epic", 18., WHITE))
                .child(label(
                    49.,
                    26.,
                    w - 98.,
                    "Имя и настройки аккаунта Epic Games",
                    15.,
                    MED,
                    WHITE,
                ))
                .child(glyph(w - 36., 26., "external", 16., SOFT));
            page =
                page.child(click("edit-field-5", item, action(5), cx).hover(|s| s.bg(rgb(HOVER))));
            y += 52.;
        }
        (page, y + 29.)
    }

    pub(super) fn profile_header(
        &self,
        w: f32,
        h: f32,
        games: &[(usize, &Game)],
        cx: &mut Cx,
    ) -> (Div, f32) {
        if self.page == P::EpicProfile {
            return self.epic_page(w, h, games, cx);
        }
        if let Some(state) = self.wardrobe_state() {
            return self.wardrobe_page(state, w, h, cx);
        }
        if self.editor_open() {
            return self.steam_editor_page(w, h, cx);
        }
        if self.on_steam_profile() {
            let pad = self.studio.pad;
            let width = w + pad * 2.;
            return self.visitor(rect(-pad, 0., width, h), width, h, cx);
        }
        let inventory = self.region.includes(Store::Steam);
        let mut left = w;
        let mut page = rect(0., 0., w, h)
            .child(visitor::profile_back("profile-back", 0., 43., cx))
            .child(self.profile_hero(w, games));
        let actions = [
            (
                "accounts",
                "Кто играет?",
                "people",
                164.,
                650.,
                A::Show(if self.demo { D::Profile } else { D::Players }),
            ),
            (
                "profile-balance",
                "Баланс",
                "bag",
                119.,
                742.,
                A::Show(D::Balances),
            ),
            (
                "profile-edit",
                if self.rt.decorations.editing {
                    "Закрыть настройки"
                } else {
                    "Изменить профиль"
                },
                "gear",
                191.,
                if inventory { 1024. } else { 870. },
                action(0),
            ),
            (
                "profile-inventory",
                "Инвентарь",
                "grid",
                141.,
                865.,
                A::Ui(Cmd::Inventory(crate::inventory::Action::Open)),
            ),
        ];
        for (id, caption, icon, width, min_width, go) in actions {
            if id == "profile-inventory" && !inventory {
                continue;
            }
            let (bw, text) = if w >= min_width {
                (width, caption)
            } else {
                (42., "")
            };
            left -= bw;
            page = page.child(btn(id, left, 43., bw, 40., text, icon, go, cx));
            left -= 11.;
        }
        let title_width = left - visitor::BACK_SPACE;
        if title_width >= 114. {
            page = page.child(label(
                visitor::BACK_SPACE,
                61.,
                title_width,
                if title_width < 174. {
                    "Профиль"
                } else {
                    "Профиль DASH"
                },
                if title_width < 229. { 23. } else { 30. },
                BOLD,
                WHITE,
            ));
        }
        let mut y = 400.;
        if self.rt.decorations.editing {
            // The editor already includes both provider links. Show account
            // cards only in the overview, keeping each destination available once.
            let (page, end) = self.edit_profile_section(page, w, y, cx);
            return (page, end + 16.);
        }
        let cw = (w - 14.) / 2.;
        for (i, store) in [Store::Steam, Store::Epic].into_iter().enumerate() {
            let count = games
                .iter()
                .filter(|(_, g)| g.available(Some(store), false))
                .count();
            let link = match store {
                Store::Steam if self.rt.steam.id.is_some() => Some(P::SteamProfile),
                Store::Epic if self.rt.egs.library.is_some() => Some(P::EpicProfile),
                _ => None,
            };
            let title = if i == 0 {
                self.rt.steam.name.as_str()
            } else {
                self.rt.egs.library.as_ref().map_or("", |v| v.name.as_str())
            };
            let sub = if link.is_some() && !title.is_empty() {
                title.to_string()
            } else if link.is_none() && !self.demo {
                "Подключить аккаунт".into()
            } else {
                model::count(count)
            };
            let row = rect((cw + 14.) * i as f32, y, cw, 77.)
                .rounded(px(14.))
                .bg(rgb(PANEL))
                .child(
                    fade(
                        cw,
                        77.,
                        100.,
                        if i == 0 { 0x397bb939 } else { 0xe2bf921c },
                        0x15151500,
                        0.8,
                    )
                    .rounded(px(14.)),
                )
                .child(glyph(19., 38., store.icon(), 25., WHITE))
                .child(label(59., 26., cw - 107., store.label(), 16., BOLD, WHITE))
                .child(label(59., 51., cw - 107., sub, 14., REG, SOFT))
                .child(glyph(
                    cw - 36.,
                    38.,
                    if link.is_some() { "right" } else { "plus" },
                    16.,
                    MUTED,
                ));
            page = page.child(
                click(
                    format!("account-card-{i}"),
                    row,
                    link.map(A::Go).unwrap_or(A::Show(D::Players)),
                    cx,
                )
                .hover(|s| s.bg(rgb(HOVER))),
            );
        }
        y += 108.;
        (page, y + 16.)
    }
}

impl Launcher {
    pub(super) fn community_profile_popup(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let root = rect(0., 0., w, h).occlude().child(
            click(
                "mini-dismiss",
                rect(0., 0., w, h).bg(rgba(0x07090cc9)),
                A::Dismiss,
                cx,
            )
            .cursor_default(),
        );
        let Some(id) = self.profile_id() else {
            return root;
        };
        let Some(data) = self
            .rt
            .decorations
            .get(id)
            .filter(|p| p.public.visibility == crate::profile::community::Visibility::Public)
        else {
            return root;
        };
        let width = (w - 60.).clamp(280., 526.);
        let height = 270.;
        let mut card = rect((w - width) / 2., (h - height) / 2., width, height)
            .rounded(px(19.))
            .overflow_hidden()
            .occlude()
            .bg(rgb(data.panel.unwrap_or(0x283249)));
        if let Some(media) = self.profile_media(id, Slot::MiniProfile, width, height, 19.) {
            card = card.child(media);
        }
        #[cfg(feature = "previews")]
        {
            card = card.child(picture("rdr2", Small, width, height, 19.));
        }
        let mut face = rect(26., 103., 96., 96.);
        if let Some(image) = self.steam_portrait(id, 96.) {
            face = face.child(image);
        } else {
            #[cfg(feature = "previews")]
            {
                face = face.child(picture("hollow-knight", Face, 96., 96., 12.));
            }
            #[cfg(not(feature = "previews"))]
            {
                face = face.child(glyph(21., 48., "steam", 54., WHITE));
            }
        }
        let since = data
            .public
            .member_since
            .map(|year| format!("В Steam с {year} года"))
            .unwrap_or_default();
        let mut summary = data
            .level
            .map(|n| format!("Уровень {n}"))
            .unwrap_or_default();
        let badges = visitor::sidebar::badge_total(&data.public, &self.profile_game_filter());
        if let Some(count) = badges {
            if !summary.is_empty() {
                summary.push_str("   ·   ");
            }
            summary.push_str(&format!("Значки  {count}"));
        }
        card = card
            .child(fade(width, height, 0., 0x080a10fb, 0x10131c44, 0.93).rounded(px(19.)))
            .child(glyph(25., 34., "steam", 23., WHITE))
            .child(label(
                59.,
                34.,
                width - 137.,
                "Мини-профиль",
                16.,
                MED,
                WHITE,
            ))
            .child(btn(
                "close-mini",
                width - 55.,
                15.,
                38.,
                38.,
                "",
                "x",
                A::Dismiss,
                cx,
            ))
            .child(face)
            .child(label(
                150.,
                121.,
                width - 178.,
                data.name.clone(),
                23.,
                BOLD,
                WHITE,
            ))
            .child({
                let row = rect(144., 142., width - 164., 32.)
                    .rounded(px(6.))
                    .child(label(
                        6.,
                        16.,
                        width - 178.,
                        summary,
                        15.,
                        MED,
                        if badges.is_some() { 0x9cd9ff } else { SOFT },
                    ));
                if badges.is_some() {
                    row.id("mini-badges")
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff15)))
                        .on_click(cx.listener(move |me, _, _, cx| {
                            if me.popup == D::SteamMini && me.profile_id() == Some(id) {
                                me.popup = D::None;
                                me.open_profile_shelf(
                                    id,
                                    crate::profile::shelves::Kind::Badges,
                                    cx,
                                );
                                cx.notify();
                            }
                        }))
                        .into_any_element()
                } else {
                    row.into_any_element()
                }
            })
            .child(label(150., 185., width - 178., since, 14., REG, SOFT));
        root.child(rounded_edges(card, width, height, 19.))
    }
}
