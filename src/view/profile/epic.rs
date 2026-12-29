use super::*;
use crate::accounts::epic::{GameLicense, Library};
#[cfg(test)]
use ::core::prelude::v1::test;
use std::{cmp::Reverse, collections::HashMap};

const GOLD: u32 = 0xffd5a5;

struct Title<'a> {
    index: usize,
    game: &'a Game,
    license: &'a GameLicense,
    installed: bool,
    activity: bool,
}

fn titles<'a>(app: &Launcher, library: &'a Library, games: &[(usize, &'a Game)]) -> Vec<Title<'a>> {
    // DASH merges accounts and editions. Only the exact active license proves
    // ownership, including when a different copy of the game is installed.
    let licenses: HashMap<_, _> = library
        .games
        .iter()
        .filter(|item| !item.app.is_empty())
        .map(|item| (item.app.as_str(), item))
        .collect();
    let mut list: Vec<_> = games
        .iter()
        .filter_map(|&(index, game)| {
            let (source, license) = game
                .sources
                .iter()
                .filter_map(|source| {
                    let Target::Epic(key) = &source.target else {
                        return None;
                    };
                    Some((source, *licenses.get(key.as_str())?))
                })
                .max_by_key(|(source, _)| !source.dir.as_os_str().is_empty())?;
            // Play history is keyed by game, not by launch target or player.
            let activity = (game.time > 0 || game.stamp > 0)
                && game.sources.len() == 1
                && app.rt.owners(&source.target) == [app.rt.egs.generation];
            Some(Title {
                index,
                game,
                license,
                installed: !source.dir.as_os_str().is_empty(),
                activity,
            })
        })
        .collect();
    list.sort_by_key(|t| {
        Reverse((
            t.activity,
            if t.activity { t.game.stamp } else { 0 },
            t.installed,
            t.game.favorite,
        ))
    });
    list
}

fn hero(w: f32, library: &Library, titles: &[Title], friends: Option<usize>) -> (Div, f32) {
    let compact = w < 710.;
    let pad = if compact { 21. } else { 28. };
    let side = if compact { 76. } else { 92. };
    let line = 2. * pad + side;
    let h = line + 91.;
    let mut panel = rect(0., HERO_TOP, w, h)
        .rounded(px(18.))
        .overflow_hidden()
        .bg(rgb(0x624b3c));
    if let Some(t) = titles.iter().find(|t| t.game.key != "custom") {
        panel = panel.child(picture(t.game.key, Small, w, h, 18.).opacity(0.82));
    }
    let x = pad + side + if compact { 18. } else { 24. };
    let mid = line / 2.;
    let name = library.name.trim();
    let mut meta = format!("Epic ID  {}…{}", &library.id[..6], &library.id[26..]);
    if library.country.len() == 2 && library.country.bytes().all(|c| c.is_ascii_alphabetic()) {
        meta.push_str(&format!(
            "    ·    Регион {}",
            library.country.to_ascii_uppercase()
        ));
    }
    panel = panel
        .child(fade(w, h, 90., 0x1e1916fc, 0x1e191617, 0.94))
        .child(fade(w, h, 0., 0x161413ff, 0x1614130f, 0.9))
        .child(
            rect(pad, pad, side, side)
                .rounded(px(18.))
                .bg(rgb(0x191817))
                .border_1()
                .border_color(rgba(0xffffff30))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("epic", side * 0.66, WHITE)),
        )
        .child(label(
            x,
            mid - 13.,
            w - x - pad,
            if name.is_empty() { "Epic Games" } else { name }.to_owned(),
            if compact { 23. } else { 28. },
            BOLD,
            WHITE,
        ))
        .child(label(x, mid + 19., w - x - pad, meta, 14., REG, SOFT))
        .child(rect(pad, line, w - 2. * pad, 1.).bg(rgba(0xffffff29)));
    let stats = [
        ("library", "Игры", Some(titles.len())),
        (
            "download",
            "Установлено",
            Some(titles.iter().filter(|t| t.installed).count()),
        ),
        (
            "heart",
            "В избранном",
            Some(titles.iter().filter(|t| t.game.favorite).count()),
        ),
        ("people", "Друзья", friends),
    ];
    let column = (w - 2. * pad) / if friends.is_some() { 4. } else { 3. };
    for (n, (icon, title, count)) in stats.into_iter().enumerate() {
        let Some(count) = count else { continue };
        let x = pad + n as f32 * column;
        panel = panel
            .child(glyph(x, line + 28., icon, 16., GOLD))
            .child(label(
                x + 23.,
                line + 28.,
                column - 26.,
                title,
                13.,
                MED,
                SOFT,
            ))
            .child(label(
                x,
                line + 58.,
                column - 6.,
                count.to_string(),
                22.,
                BOLD,
                WHITE,
            ));
    }
    (rounded_edges(panel, w, h, 18.), HERO_TOP + h)
}

impl Launcher {
    /// The visitor view only uses the current roster. Account settings, library
    /// history and licenses below belong exclusively to the signed-in user.
    pub(in crate::view) fn epic_friend_page(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let frame = w.min(916.);
        let left = ((w - frame) / 2.).floor();
        let compact = frame < 600.;
        let pad = if compact { 16. } else { 26. };
        let mut page = rect(0., 0., w, h)
            .child(visitor::profile_back("epic-visitor-back", left, 43., cx))
            .child(label(
                left + visitor::BACK_SPACE,
                62.,
                frame - visitor::BACK_SPACE,
                if frame < 460. {
                    "Epic Games"
                } else {
                    "Профиль Epic Games"
                },
                if compact { 23. } else { 29. },
                BOLD,
                WHITE,
            ));
        let Some(i) = self.epic_friend_index() else {
            return (
                page.child(label(
                    left,
                    136.,
                    frame,
                    "Профиль друга больше недоступен",
                    17.,
                    MED,
                    SOFT,
                )),
                h,
            );
        };
        let contact = &self.rt.contacts[i];
        let name = self
            .epic_friend_profile(contact.id)
            .map_or(contact.name.as_str(), |profile| profile.display_name());
        let (status, color) = self.contact_status(i);
        let (size, height) = if compact { (82., 177.) } else { (112., 168.) };
        let text = pad + size + 22.;
        let room = frame - text - pad - if compact { 0. } else { 144. };
        let mut hero = rect(left, 103., frame, height)
            .rounded(px(18.))
            .overflow_hidden()
            .bg(rgb(0x282e39));
        if let Some(game) = self.contact_game(i).filter(|_| contact.playing()) {
            hero =
                hero.child(picture(self.games[game].key, Small, frame, height, 18.).opacity(0.35));
        }
        let mid = if compact { 59. } else { height * 0.5 };
        hero = hero
            .child(fade(frame, height, 90., 0x141820fa, 0x19213258, 0.8))
            .child(rect(pad, mid - size * 0.5, size, size).child(self.avatar(i, size, false)))
            .child(glyph(text, mid - 32., "epic", 17., SOFT))
            .child(label(
                text + 24.,
                mid - 32.,
                room - 24.,
                "Epic Games",
                14.,
                MED,
                SOFT,
            ))
            .child(label(
                text,
                mid,
                room,
                name.to_owned(),
                if compact { 22. } else { 29. },
                BOLD,
                WHITE,
            ))
            .child(label(text, mid + 33., room, status, 15., MED, color))
            .child(self.friend_quick_controls(
                i,
                if compact { pad } else { frame - pad - 128. },
                if compact { 123. } else { mid - 18. },
                cx,
            ));
        let (fields, content) = self.epic_friend_fields(i, frame - pad * 2., cx);
        let top = 103. + height + 16.;
        let block = panel(left, top, frame, content + pad * 2., 16.)
            .child(rect(pad, pad, frame - pad * 2., content).child(fields.h(px(content))));
        page = page.child(hero).child(block);
        (page, (top + content + pad * 2. + 36.).max(h))
    }

    pub(super) fn epic_page(
        &self,
        w: f32,
        h: f32,
        games: &[(usize, &Game)],
        cx: &mut Cx,
    ) -> (Div, f32) {
        let epic = &self.rt.egs;
        let compact_edit = w < 640.;
        let edit_w = if compact_edit { 134. } else { 223. };
        let mut page = rect(0., 0., w, h)
            .child(visitor::profile_back("epic-profile-back", 0., 43., cx))
            .child(label(
                visitor::BACK_SPACE,
                62.,
                w - visitor::BACK_SPACE - 14. - edit_w,
                "Профиль Epic Games",
                if w < 710. { 24. } else { 30. },
                BOLD,
                WHITE,
            ));
        let Some(library) = epic
            .library
            .as_deref()
            .filter(|lib| crate::accounts::profiles::epic_id(&lib.id) && lib.id == epic.id)
        else {
            return (
                page.child(btn(
                    "epic-profile-accounts",
                    0.,
                    HERO_TOP,
                    205.,
                    40.,
                    "Выбрать аккаунт",
                    "people",
                    A::Show(D::Players),
                    cx,
                )),
                HERO_TOP + 82.,
            );
        };
        // A pending profile scan may still have the previous DASH privacy list.
        if !self.demo
            && self.rt.session != 0
            && self.rt.profile_key != self.rt.selected_profile_key()
        {
            return (
                page.child(label(
                    0.,
                    HERO_TOP,
                    w,
                    "Загружаем профиль…",
                    15.,
                    REG,
                    MUTED,
                )),
                HERO_TOP + 52.,
            );
        }
        let titles = titles(self, library, games);
        let friends = epic.friends.then_some(epic.social.contacts.len());
        let (header, end) = hero(w, library, &titles, friends);
        page = page
            .child(btn(
                "epic-profile-edit",
                w - edit_w,
                43.,
                edit_w,
                40.,
                if compact_edit {
                    "Изменить"
                } else {
                    "Изменить на сайте Epic"
                },
                "external",
                action(5),
                cx,
            ))
            .child(header);
        let y = end + 39.;
        page = page.child(label(0., y, w, "Мои игры", 22., BOLD, WHITE));
        if titles.is_empty() {
            return (
                page.child(label(0., y + 40., w, "Нет игр для показа", 15., REG, MUTED)),
                y + 92.,
            );
        }
        let cols = if w < 878. { 1 } else { 2 };
        let cw = (w + 14.) / cols as f32 - 14.;
        let top = y + 32.;
        let first = ((self.scroll - top) / 106.).floor().max(0.) as usize * cols;
        for (n, title) in titles.iter().enumerate().skip(first) {
            let x = (n % cols) as f32 * (cw + 14.);
            let y = top + (n / cols) as f32 * 106.;
            if y > self.scroll + h + 50. {
                break;
            }
            page = page.child(self.epic_profile_game(title, x, y, cw, cx));
        }
        (page, top + titles.len().div_ceil(cols) as f32 * 106. + 28.)
    }

    fn epic_profile_game(&self, title: &Title, x: f32, y: f32, w: f32, cx: &mut Cx) -> Button {
        let game = title.game;
        let i = title.index;
        let mut sub = if title.installed {
            "Установлена"
        } else {
            "В библиотеке"
        }
        .to_owned();
        if title.activity {
            if game.time > 0 {
                sub = format!("{} в DASH", duration(game.time));
            }
            if game.stamp > 0 {
                sub.push_str(&format!("   ·   {}", library::age(game.stamp)));
            }
        } else if !title.license.developer.is_empty() {
            sub.push_str(&format!("   ·   {}", title.license.developer));
        }
        let mut thumb = rect(10., 10., 128., 72.)
            .bg(rgb(HOVER))
            .rounded(px(9.))
            .overflow_hidden();
        let fallback = || glyph(50., 36., "game", 28., SOFT);
        thumb = if game.key == "custom" {
            thumb.child(fallback())
        } else {
            thumb.child(
                picture(game.key, Small, 128., 72., 9.)
                    .with_fallback(move || fallback().into_any_element()),
            )
        };
        let xp = self
            .selected_epic_player(i)
            .filter(|(player, app)| {
                player.generation == self.rt.egs.generation && *app == title.license.app
            })
            .and_then(|_| self.epic_xp_total(i));
        let text_w = w - 192.;
        let mut tile = rect(x, y, w, 92.)
            .rounded(px(14.))
            .bg(rgb(PANEL))
            .when(!self.moving_source(i, x + 10., y + 10.), |tile| {
                tile.child(thumb)
            })
            .child(label(
                154.,
                if xp.is_some() { 23. } else { 32. },
                text_w,
                title.license.title.clone(),
                16.,
                MED,
                WHITE,
            ))
            .child(label(
                154.,
                if xp.is_some() { 46. } else { 59. },
                text_w,
                sub,
                13.,
                REG,
                SOFT,
            ))
            .child(glyph(w - 29., 46., "right", 17., MUTED));
        if let Some((earned, total)) = xp {
            tile = tile
                .child(glyph(154., 69., "trophy", 14., GOLD))
                .child(label(
                    175.,
                    69.,
                    text_w - 21.,
                    format!("{earned} / {total} XP"),
                    13.,
                    MED,
                    GOLD,
                ));
        }
        click(
            format!("epic-profile-game-{i}"),
            tile,
            A::Ui(Cmd::Open(i, [x + 10., y + 10. - self.scroll, 128., 72.])),
            cx,
        )
        .hover(|style| style.bg(rgb(HOVER)))
    }
}

#[cfg(test)]
#[gpui::test]
fn epic_profile_matches_licenses_without_mixing_activity(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |app, cx| {
        app.preview_epic_awards(cx);
        let i = app.index("cyberpunk");
        let mut game = app.games[i].clone();
        game.time = 60;
        let library = app.rt.egs.library.as_deref().unwrap();
        let mut other = game.clone();
        other.sources[0].target = Target::Epic("another:cyberpunk:sample".into());
        other.sources[0].dir = "C:\\Games".into();
        let list = titles(app, library, &[(i, &game), (i + 1, &other)]);
        assert_eq!(list.len(), 1);
        assert!(list[0].activity && !list[0].installed);

        game.sources.push(other.sources.remove(0));
        let list = titles(app, library, &[(i, &game)]);
        assert!(!list[0].activity && !list[0].installed);
        game.sources[0].dir = "C:\\Games".into();
        assert!(titles(app, library, &[(i, &game)])[0].installed);

        game.sources.truncate(1);
        let mut second = crate::accounts::epic::Epic::default();
        second.generation = app.rt.egs.generation + 1;
        second.id = "b".repeat(32);
        second.library = Some(std::sync::Arc::new(Library {
            id: second.id.clone(),
            ..library.clone()
        }));
        app.rt.accounts.epic.push(second);
        app.rt.accounts.invalidate_owners();
        assert!(!titles(app, library, &[(i, &game)])[0].activity);
    });
}
