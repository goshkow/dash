use super::*;
use crate::profile::community::Contact;
use crate::profile::gallery::Kind;
use crate::profile::shelves::Kind as Shelf;

const ONLINE: u32 = 0x57cbde;
const PLAYING: u32 = 0x90ba3c;
const OFFLINE: u32 = 0x9b9b9b;

fn presence_tint(text: &str) -> u32 {
    if text.starts_with("В игре") || text.starts_with("In-Game") {
        PLAYING
    } else if matches!(
        text,
        "В сети"
            | "Сейчас в сети"
            | "В сети сейчас"
            | "Online"
            | "Currently Online"
            | "Отошёл"
            | "Away"
            | "Не беспокоить"
    ) {
        ONLINE
    } else {
        OFFLINE
    }
}

fn count_row(x: f32, y: f32, w: f32, title: &'static str, value: Option<u32>) -> Div {
    let mut line = rect(x, y, w, 32.)
        .flex()
        .items_end()
        .gap(px(8.))
        .overflow_hidden();
    line = line.child(font(title, 14., REG, WHITE).truncate().mb(px(5.)));
    if let Some(n) = value {
        line = line.child(font(n.to_string(), 24., FontWeight::LIGHT, OFFLINE).flex_none());
    }
    line
}

// The count covers the whole collection, including badges outside the four
// sidebar slots. Suppress it if a known badge had to be hidden anywhere.
pub(in crate::view::profile) fn badge_total(
    p: &Overview,
    allowed: &dyn Fn(u32, &str) -> bool,
) -> Option<u32> {
    p.total_badges.filter(|&n| {
        p.visibility == Visibility::Public
            && (n != 0 || p.badges.is_empty())
            && p.sidebar_badges.iter().all(|&i| i < p.badges.len())
            && p.badges.iter().all(|b| visible_badge(b, allowed))
    })
}

pub(in crate::view::profile) fn shelf_link(
    tile: Div,
    key: impl Into<SharedString>,
    id: u64,
    kind: Shelf,
    cx: &mut Cx,
) -> Button {
    tile.id(ElementId::Name(key.into()))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xffffff12)))
        .active(|s| s.opacity(0.8))
        .on_click(cx.listener(move |me, _, _, cx| {
            // A badge can sit inside a clickable recent-game card.
            cx.stop_propagation();
            me.open_profile_shelf(id, kind, cx);
        }))
}

fn member(c: &Contact, x: f32, y: f32, w: f32, compact: bool, friend: bool) -> Div {
    let image = if c.image.is_empty() {
        rect(0., 0., 32., 32.)
            .rounded(px(4.))
            .bg(rgb(0x293342))
            .child(glyph(
                6.,
                16.,
                if friend { "person" } else { "people" },
                20.,
                INK,
            ))
    } else {
        artwork(&c.image, 32., 32., false)
    };
    let tint = if friend {
        presence_tint(&c.detail)
    } else {
        WHITE
    };
    let mut line = rect(x, y, w, 42.).rounded(px(4.)).child(
        rect(0., 3., 36., 36.)
            .rounded(px(4.))
            .bg(rgb(if friend { tint } else { 0x303030 }))
            .child(rect(2., 2., 32., 32.).child(image)),
    );
    if !compact {
        let tw = if let Some(level) = c.level {
            line = line.child(level_ring(w - 33., 5., level));
            w - 84.
        } else {
            w - 46.
        };
        line = line
            .child(label(44., 13., tw, c.name.clone(), 13., REG, tint))
            .child(label(
                44.,
                30.,
                tw,
                c.detail.clone(),
                12.,
                REG,
                if friend { tint } else { INK },
            ));
    }
    line
}

impl Launcher {
    pub(super) fn community_status(
        &self,
        id: u64,
        info: Option<&Overview>,
        allowed: &dyn Fn(u32, &str) -> bool,
    ) -> (String, String, u32) {
        let Some(info) = info else {
            return (String::new(), String::new(), OFFLINE);
        };
        if let Some(i) = self.friend_contact(id) {
            let f = &self.rt.contacts[i];
            if f.store == Store::Steam && f.availability != Availability::Unknown {
                if f.playing() && allowed(f.app, &f.game) {
                    return ("В игре".into(), self.contact_title(i), PLAYING);
                }
                return (
                    f.availability.label().into(),
                    String::new(),
                    if f.availability.online() {
                        ONLINE
                    } else {
                        OFFLINE
                    },
                );
            }
        }
        let status = &info.status;
        let game = &info.in_game;
        if !game.is_empty() {
            // Some Community pages provide the current game's name but no
            // application link. Only match the owner's private titles then.
            if !allowed(info.in_game_app, game)
                || (info.in_game_app == 0
                    && self.rt.steam.id == Some(id)
                    && !self.rt.prefs.private.is_empty()
                    && self
                        .games
                        .iter()
                        .any(|g| self.rt.prefs.private.contains(&g.uid) && g.matches_name(game)))
            {
                return ("В сети".into(), String::new(), ONLINE);
            }
            return (status.clone(), game.clone(), PLAYING);
        }
        (status.clone(), String::new(), presence_tint(status))
    }

    pub(super) fn community_sidebar(
        &self,
        id: u64,
        data: &Details,
        w: f32,
        compact: bool,
        allowed: &dyn Fn(u32, &str) -> bool,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let p = &data.public;
        let owner = self.rt.steam.id == Some(id) && self.rt.decorations.friend.is_none();
        let count = |title: &str| p.stats.iter().find(|s| s.label == title).map(|s| s.value);
        let mut side = rect(0., 0., w, 0.).rounded(px(6.)).bg(rgba(CARD));
        let width = w - 20.;
        let mut y = 10.;
        let (status, game, tint) = self.community_status(id, Some(p), allowed);
        if !status.is_empty() {
            side = side.child(label(
                10.,
                y + 13.,
                width,
                status,
                20.,
                FontWeight::LIGHT,
                tint,
            ));
            y += 26.;
            if !game.is_empty() {
                side = side.child(label(10., y + 11., width, game, 15., REG, tint));
                y += 22.;
            }
            y += if compact { 8. } else { 32. };
        }
        let awards = count("Награды профиля");
        let has_awards = awards.is_some() || !p.awards.is_empty();
        let badges = p
            .sidebar_badges
            .iter()
            .filter_map(|&i| p.badges.get(i))
            .filter(|b| visible_badge(b, allowed))
            .collect::<Vec<_>>();
        let total = badge_total(p, allowed);
        let pair = compact && has_awards;
        let group_w = if pair { width / 2. - 6. } else { width };
        let step = ((group_w - 54.) / 3.).min(70.);
        let gap = if compact { 10. } else { 40. };
        let start = y;
        if has_awards {
            side = side.child(count_row(10., y, group_w, "Награды профиля", awards));
            y += 33.;
            for (i, url) in p.awards.iter().take(4).enumerate() {
                side = side.child(
                    rect(10. + step * i as f32, y, 50., 50.).child(artwork(url, 50., 50., true)),
                );
            }
            if !p.awards.is_empty() {
                y += 50.;
            }
            y += gap;
        }
        // Steam can omit the entire preview even on a public profile. The
        // collection itself, not the sidebar sample, determines its contents.
        {
            let x = if pair { 10. + width / 2. + 6. } else { 10. };
            let top = if pair { start } else { y };
            let heading = count_row(x, top, group_w, "Значки", total);
            side = side.child(shelf_link(
                heading.child(glyph(group_w - 20., 16., "right", 14., INK)),
                "profile-badges",
                id,
                Shelf::Badges,
                cx,
            ));
            for (i, badge) in badges.iter().take(4).enumerate() {
                let dx = step * i as f32;
                let tip = rect(-dx, 55., group_w, 34.)
                    .bg(rgb(0x202633))
                    .rounded(px(4.))
                    .opacity(0.)
                    .group_hover("profile-badge", |s| s.opacity(1.))
                    .child(label(
                        6.,
                        9.,
                        group_w - 12.,
                        badge.title.clone(),
                        12.,
                        REG,
                        WHITE,
                    ))
                    .child(label(
                        6.,
                        24.,
                        group_w - 12.,
                        badge.detail.clone(),
                        11.,
                        REG,
                        INK,
                    ));
                let mut tile = rect(x + dx, top + 33., 54., 54.)
                    .group("profile-badge")
                    .child(badge_art(badge, i, 54.));
                if !compact {
                    tile = tile.child(tip);
                }
                side = side.child(shelf_link(
                    tile.rounded(px(4.)),
                    format!("profile-badge-{i}"),
                    id,
                    Shelf::Badges,
                    cx,
                ));
            }
            y = y.max(top + 33. + if badges.is_empty() { 0. } else { 54. } + gap);
        }

        let mut links = Vec::new();
        for stat in &p.stats {
            if matches!(stat.label, "Награды профиля" | "Группы" | "Друзья")
            {
                continue;
            }
            if stat.label == "Игры" && p.inventory && count("Инвентарь").is_none() {
                links.push((stat.label, Some(stat.value)));
                links.push(("Инвентарь", None));
            } else {
                links.push((stat.label, Some(stat.value)));
            }
        }
        if p.inventory && !links.iter().any(|entry| entry.0 == "Инвентарь") {
            links.insert(0, ("Инвентарь", None));
        }
        let n = if compact { 2 } else { 1 };
        let cell = width / n as f32;
        for (i, &(title, value)) in links.iter().enumerate() {
            let line = count_row(
                10. + cell * (i % n) as f32,
                y + 33. * (i / n) as f32,
                cell,
                title,
                value,
            );
            let album = match title {
                "Скриншоты" => Some(Kind::Screenshots),
                "Иллюстрации" => Some(Kind::Artwork),
                _ => None,
            };
            if let Some(kind) = album.filter(|_| value.unwrap_or_default() > 0) {
                side = side.child(
                    line.child(glyph(cell - 20., 16., "right", 14., INK))
                        .id(format!("steam-album-{title}"))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff12)))
                        .on_click(cx.listener(move |me, _, _, cx| {
                            me.open_profile_gallery(id, kind, cx);
                        })),
                );
                continue;
            }
            if title == "Руководства" && value.unwrap_or_default() > 0 {
                side = side.child(shelf_link(
                    line.child(glyph(cell - 20., 16., "right", 14., INK)),
                    "profile-guides",
                    id,
                    Shelf::Guides,
                    cx,
                ));
                continue;
            }
            if title == "Обзоры" && value.unwrap_or_default() > 0 {
                side = side.child(shelf_link(
                    line.child(glyph(cell - 20., 16., "right", 14., INK)),
                    "profile-reviews",
                    id,
                    Shelf::Reviews,
                    cx,
                ));
                continue;
            }
            if title == "Игры" && value.unwrap_or_default() > 0 {
                side = side.child(shelf_link(
                    line.child(glyph(cell - 20., 16., "right", 14., INK)),
                    "profile-games",
                    id,
                    Shelf::Games,
                    cx,
                ));
                continue;
            }
            let dest = match title {
                "Игры" => Some(A::Go(P::Games)),
                "Инвентарь" => Some(A::Ui(Cmd::Inventory(crate::inventory::Action::Open))),
                _ => None,
            };
            side = if let Some(dest) = dest.filter(|_| owner) {
                side.child(
                    click(format!("steam-stat-{title}"), line, dest, cx)
                        .hover(|s| s.bg(rgba(0xffffff0f))),
                )
            } else {
                side.child(line)
            };
        }
        if !links.is_empty() {
            y += 33. * links.len().div_ceil(n) as f32 + gap;
        }
        let start = y;
        for (title, contacts, friend) in
            [("Группы", &p.groups, false), ("Друзья", &p.friends, true)]
        {
            if count(title).is_none() && contacts.is_empty() {
                continue;
            }
            let x = if compact && friend { 10. + cell } else { 10. };
            let top = if compact { start } else { y };
            let line = count_row(x, top, cell, title, count(title));
            side = if friend && owner {
                side.child(
                    click("steam-friends", line, A::Go(P::Friends), cx)
                        .hover(|s| s.bg(rgba(0xffffff0f))),
                )
            } else {
                side.child(line)
            };
            let mut bottom = top + 33.;
            for (i, c) in contacts.iter().enumerate() {
                let dx = if compact { 42. * i as f32 } else { 0. };
                let row = member(
                    c,
                    x + dx,
                    bottom,
                    if compact { 36. } else { cell },
                    compact,
                    friend,
                );
                if let Some(peer) = c.id.filter(|&peer| peer != id) {
                    side = side.child(
                        row.id(format!("community-friend-{i}"))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xffffff12)))
                            .on_click(cx.listener(move |me, _, _, cx| {
                                if me.profile_id() == Some(id)
                                    && me.rt.decorations.get(id).is_some_and(|p| {
                                        p.public.friends.iter().any(|c| c.id == Some(peer))
                                    })
                                {
                                    if me.rt.steam.id == Some(peer) {
                                        me.goto(P::SteamProfile);
                                    } else {
                                        me.show_steam_profile(peer);
                                    }
                                    cx.notify();
                                }
                            })),
                    );
                } else {
                    side = side.child(row);
                }
                if !compact {
                    bottom += 46.;
                }
            }
            if compact && !contacts.is_empty() {
                bottom += 42.;
            }
            y = y.max(bottom + gap);
        }
        (side.h(px(y)), y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn badge_count_omits_hidden_favorites_and_keeps_real_zero() {
        let allowed = |app: u32, _: &str| app != 42;
        let mut p = Overview {
            visibility: Visibility::Public,
            ..Default::default()
        };
        assert_eq!(badge_total(&p, &allowed), None);
        p.total_badges = Some(0);
        assert_eq!(badge_total(&p, &allowed), Some(0));
        p.total_badges = Some(5);
        p.badges.push(Badge::default());
        p.sidebar_badges.push(0);
        assert_eq!(badge_total(&p, &allowed), Some(5));
        p.badges.push(Badge {
            app: 42,
            favorite: true,
            ..Default::default()
        });
        assert_eq!(badge_total(&p, &allowed), None);
        p.visibility = Visibility::Private;
        assert_eq!(badge_total(&p, &|_, _| true), None);
    }
}
