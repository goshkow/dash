use super::*;
use crate::profile::wardrobe::{Action as Wear, Phase, State};
use dash_cm::wardrobe::{Artwork, Item, Slot};
use gpui::{App, Asset, ImageCacheError, Img, RenderImage, Window};
use std::{collections::VecDeque, sync::Arc};

mod portrait;

fn wear(action: Wear) -> A {
    A::Ui(Cmd::Wardrobe(action))
}

fn symbol(slot: Slot) -> &'static str {
    match slot {
        Slot::Background => "grid",
        Slot::MiniProfile => "people",
        Slot::Frame => "expand",
        Slot::Avatar => "person",
    }
}

pub(super) const PREVIEW_TOP: f32 = 112.;

pub(super) fn card_size(w: f32, mini: bool) -> (f32, f32) {
    let wide = w >= 800.;
    let left = if wide { (w * 0.43).round() } else { w };
    let h = if mini {
        (left * 0.54).clamp(196., if wide { 308. } else { 248. })
    } else if wide {
        (left * 0.66).clamp(258., 380.)
    } else {
        (w * 0.30).clamp(172., 230.)
    };
    (left, h)
}

impl Launcher {
    pub(super) fn profile_media(
        &self,
        owner: u64,
        slot: Slot,
        w: f32,
        h: f32,
        r: f32,
    ) -> Option<AnyElement> {
        if self
            .wardrobe_state()
            .is_some_and(|s| s.owner == owner && s.hides_art(slot))
        {
            // A decoded frame from the previous selection may still exist.
            return None;
        }
        let profile = &self.rt.decorations;
        let motion = self.motion && profile.animating(owner);
        let frame = match slot {
            Slot::Background
                if self.popup == D::SteamMini
                    || self
                        .wardrobe_state()
                        .is_some_and(|s| s.slot == Slot::MiniProfile) =>
            {
                &None
            }
            Slot::Background | Slot::MiniProfile => &profile.background.frame,
            Slot::Avatar => &profile.avatar_video.frame,
            Slot::Frame => &None,
        };
        let id = format!("profile-{owner}-{slot:?}-{w}");
        if let Some(frame) = frame.as_ref().filter(|_| motion) {
            return Some(
                art::framed(img(frame.clone()), w, h, r)
                    .id(id)
                    .into_any_element(),
            );
        }
        #[cfg(feature = "previews")]
        if let Some(item) = self.wardrobe_state().and_then(|state| state.preview(slot)) {
            return media(item, w, h, r).map(IntoElement::into_any_element);
        }
        let art = self.profile_art(owner, slot)?;
        if motion && !slot.is_background() {
            if let Some(url) = &art.animation {
                return Some(portrait::animation(
                    url,
                    art.poster.as_deref(),
                    slot,
                    w,
                    h,
                    r,
                    id,
                ));
            }
        }
        photo(art, motion, w, h, r, id).map(IntoElement::into_any_element)
    }

    pub(super) fn wardrobe_entry(&self, w: f32, y: f32, cx: &mut Cx) -> Button {
        let d = panel(0., y, w, 78., 14.)
            .child(
                rect(16., 16., 44., 44.)
                    .rounded(px(11.))
                    .bg(rgb(EDGE))
                    .child(glyph(11., 22., "steam", 22., WHITE)),
            )
            .child(label(
                76.,
                27.,
                w - 126.,
                "Оформление Steam",
                17.,
                BOLD,
                WHITE,
            ))
            .child(label(
                76.,
                51.,
                w - 126.,
                if w >= 550. {
                    "Фоны профиля и мини-профиля, анимированные аватары и рамки"
                } else {
                    "Фоны, мини-профиль, аватары и рамки"
                },
                14.,
                REG,
                MUTED,
            ))
            .child(glyph(w - 36., 39., "right", 17., SOFT));
        click("customize-steam", d, wear(Wear::Open), cx).hover(|s| s.bg(rgb(HOVER)))
    }

    fn preview_card(&self, s: &State, w: f32, h: f32) -> Div {
        let info = self.rt.decorations.get(s.owner);
        let mini = s.slot == Slot::MiniProfile;
        let background = s.background();
        let mut d = rect(0., 0., w, h)
            .rounded(px(18.))
            .overflow_hidden()
            .bg(rgb(EDGE));
        let image = |slot, x: f32, y: f32, r: f32| self.profile_media(s.owner, slot, x, y, r);
        if let Some(bg) = image(background, w, h, 18.) {
            d = d.child(bg);
        } else if mini {
            if s.preview(background).is_some() {
                d = d.child(
                    label(0., h * 0.4, w, "Нет изображения", 14., REG, SOFT)
                        .text_align(TextAlign::Center),
                );
            }
        }
        let (side, pad) = if mini {
            ((w * 0.17).clamp(64., 82.), 20.)
        } else if h < 250. {
            (74., 22.)
        } else {
            (98., 28.)
        };
        let x = pad + side + if mini { 18. } else { 24. };
        let mid = h - pad - side / 2.;
        let mut face = rect(pad, mid - side / 2., side, side)
            .rounded(px(12.))
            .bg(rgb(HOVER));
        if let Some(photo) = info
            .and_then(|m| m.avatar.as_ref())
            .or(self.rt.avatar.as_ref())
            .filter(|_| s.slot != Slot::Avatar || !s.changed() || s.removing(Slot::Avatar))
        {
            face = face.child(art::framed(img(photo.clone()), side, side, 12.).id("try-on-photo"));
        } else {
            face = face.child(glyph(side / 2. - 16., side / 2., "person", 32., SOFT));
        }
        if let Some(avatar) = image(Slot::Avatar, side, side, 12.) {
            face = face.child(rect(0., 0., side, side).child(avatar));
        }
        let fw = side * 1.2;
        if let Some(f) = image(Slot::Frame, fw, fw, 0.) {
            face = face.child(rect(-side * 0.1, -side * 0.1, fw, fw).child(f));
        }
        let badge = if mini {
            let strip = side + pad - 8.;
            d = d
                .child(fade(w, h, 0., 0x0b0b0dc9, 0x0b0b0d00, 0.75).rounded(px(18.)))
                .child(
                    rect(0., h - strip, w, strip)
                        .bg(rgba(0x101012ca))
                        .border_t_1()
                        .border_color(rgba(0xffffff1c)),
                );
            "Мини-профиль"
        } else {
            d = d.child(fade(w, h, 0., 0x080808f5, 0x08080809, 0.93).rounded(px(18.)));
            if s.changed() {
                "Предпросмотр"
            } else {
                "Ваш профиль"
            }
        };
        let caption = info
            .filter(|_| mini)
            .and_then(|m| m.level)
            .map_or_else(|| "Профиль Steam".to_owned(), |n| format!("Уровень {n}"));
        d.child(
            rect(16., 16., 147., 32.)
                .rounded(px(16.))
                .bg(rgba(0x101010bc))
                .child(glyph(12., 16., "steam", 16., WHITE))
                .child(label(36., 16., 109., badge, 13., MED, WHITE)),
        )
        .child(face)
        .child(label(
            x,
            mid - if mini { 7. } else { 13. },
            w - x - pad,
            self.wardrobe_owner(s),
            if mini { 21. } else { 24. },
            BOLD,
            WHITE,
        ))
        .child(label(
            x,
            mid + if mini { 19. } else { 16. },
            w - x - pad,
            caption,
            14.,
            MED,
            SOFT,
        ))
    }

    pub(super) fn wardrobe_page(&self, s: &State, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let wide = w >= 800.;
        let mini = s.slot == Slot::MiniProfile;
        let (left, hero_h) = card_size(w, mini);
        let top = PREVIEW_TOP;
        let mut page = rect(0., 0., w, h)
            .child(visitor::profile_back("wardrobe-back", 0., 43., cx))
            .child(label(
                visitor::BACK_SPACE,
                62.,
                w - visitor::BACK_SPACE - 8.,
                "Оформление Steam",
                if w < 600. { 23. } else { 29. },
                BOLD,
                WHITE,
            ))
            .child(
                rect(0., top, left, hero_h)
                    .id("profile-preview")
                    .child(self.preview_card(s, left, hero_h)),
            );
        let caption = top + hero_h;
        let item = s.preview(s.slot);
        let removing = s.removing(s.slot);
        let active = s.equipped(s.slot);
        let name = match item {
            Some(i) => i.name.as_str(),
            None if removing => match s.slot {
                Slot::Background => "Без фона профиля",
                Slot::MiniProfile => "Без фона мини-профиля",
                Slot::Frame => "Без рамки аватара",
                Slot::Avatar => "Обычный аватар",
            },
            None if s.phase == Phase::Loading => "Загрузка…",
            None if !s.loaded() || s.equipped(s.slot).is_some() => "Нет данных о предмете",
            None => "Предмет не выбран",
        };
        let review = matches!(s.phase, Phase::Review | Phase::Saving);
        let can_apply = s.changed() && !review;
        let remove = active.filter(|_| s.phase == Phase::Ready && !can_apply);
        let space = if can_apply {
            148.
        } else if remove.is_some() {
            118.
        } else {
            0.
        };
        let subtitle = if removing {
            "После снятия"
        } else if s.changed() {
            "Выбрано для примерки"
        } else if item.is_some() {
            "Установлено"
        } else {
            "Сейчас в профиле"
        };
        page = page
            .child(label(
                2.,
                caption + 24.,
                left - space,
                subtitle,
                13.,
                REG,
                MUTED,
            ))
            .child(label(
                2.,
                caption + 49.,
                left - space - 4.,
                name.to_owned(),
                17.,
                MED,
                WHITE,
            ));
        if can_apply {
            page = page.child(primary(
                "wardrobe-review",
                left - 136.,
                caption + 15.,
                136.,
                "Сохранить",
                Wear::Review,
                cx,
            ));
        } else if let Some(id) = remove {
            page = page.child(btn(
                "wardrobe-remove",
                left - 106.,
                caption + 15.,
                106.,
                40.,
                "Снять…",
                "",
                wear(Wear::Remove(s.slot, id, s.ticket)),
                cx,
            ));
        }
        let end = caption + 78.;
        let (x, y) = if wide {
            (left + 32., top)
        } else {
            (0., end + 10.)
        };
        let right = w - x;
        if review {
            let busy = s.phase == Phase::Saving;
            let mut dialog = panel(x, y, right, 200., 16.)
                .child(label(
                    24.,
                    36.,
                    right - 48.,
                    if busy {
                        "Применяем в Steam"
                    } else if removing {
                        match s.slot {
                            Slot::Background => "Снять фон профиля?",
                            Slot::MiniProfile => "Снять фон мини-профиля?",
                            Slot::Frame => "Снять рамку аватара?",
                            Slot::Avatar => "Снять анимированный аватар?",
                        }
                    } else if mini {
                        "Изменить мини-профиль?"
                    } else {
                        "Изменить профиль Steam?"
                    },
                    20.,
                    BOLD,
                    WHITE,
                ))
                .child(label(
                    24.,
                    77.,
                    right - 48.,
                    format!("Аккаунт · {}", self.wardrobe_owner(s)),
                    15.,
                    MED,
                    SOFT,
                ))
                .child(label(
                    24.,
                    104.,
                    right - 48.,
                    if removing {
                        s.items()
                            .iter()
                            .find(|i| i.slot == s.slot && Some(i.id) == active)
                            .map_or_else(|| name.to_owned(), |i| i.name.clone())
                    } else {
                        format!(
                            "{} · {name}",
                            match s.slot {
                                Slot::Background => "Фон",
                                Slot::MiniProfile => "Фон мини-профиля",
                                Slot::Avatar => "Аватар",
                                Slot::Frame => "Рамка",
                            }
                        )
                    },
                    15.,
                    MED,
                    SOFT,
                ));
            if !busy {
                let b = ((right - 58.) / 2.).min(146.);
                dialog = dialog
                    .child(btn(
                        "wardrobe-cancel",
                        24.,
                        136.,
                        b,
                        40.,
                        "Отмена",
                        "",
                        A::Back,
                        cx,
                    ))
                    .child(primary(
                        "wardrobe-apply",
                        34. + b,
                        136.,
                        b,
                        if removing {
                            "Снять"
                        } else {
                            "Применить"
                        },
                        Wear::Apply(s.ticket),
                        cx,
                    ));
            }
            return (page.child(dialog), end.max(y + 200.) + 32.);
        }
        let tabs = [
            (Slot::Background, "Фоны"),
            (Slot::Avatar, "Аватары"),
            (Slot::Frame, "Рамки"),
            (Slot::MiniProfile, "Мини-профиль"),
        ];
        let stacked = right < 392.;
        let tab_w = if stacked {
            ((right - 8.) / 2.).floor()
        } else {
            ((right - 24. - 44.) / 4.).floor().min(122.)
        };
        for (n, (slot, title)) in tabs.into_iter().enumerate() {
            let col = if stacked { n % 2 } else { n };
            page = page.child(chip(
                format!("wardrobe-{n}"),
                x + col as f32 * (tab_w + 8.),
                y + if stacked && n >= 2 { 45. } else { 0. },
                if !stacked && slot == Slot::MiniProfile {
                    tab_w + 44.
                } else {
                    tab_w
                },
                title,
                s.slot == slot,
                wear(Wear::Tab(slot)),
                cx,
            ));
        }
        let mut items: Vec<_> = s
            .items()
            .iter()
            .filter(|item| item.slot == s.slot)
            .collect();
        items.sort_by_key(|i| Some(i.id) != active);
        let mut start = y + if stacked { 98. } else { 53. };
        if items.is_empty() {
            let waiting = s.phase == Phase::Loading;
            let title = if waiting {
                "Загружаем предметы"
            } else if s.loaded() {
                "В этой категории пока пусто"
            } else {
                "Нет доступа к предметам"
            };
            let note = s.message.unwrap_or(if waiting {
                "Получаем данные из Steam"
            } else {
                "В Steam можно посмотреть доступное оформление."
            });
            let mut empty = panel(x, start, right, 182., 16.)
                .child(label(22., 35., right - 44., title, 18., BOLD, WHITE))
                .child(rect(22., 59., right - 44., 47.).child(font(note, 14., REG, MUTED)));
            if !waiting && s.connected() {
                empty = empty.child(btn(
                    "wardrobe-retry",
                    22.,
                    119.,
                    152.,
                    39.,
                    "Обновить список",
                    "",
                    wear(Wear::Retry),
                    cx,
                ));
            }
            return (page.child(empty), end.max(start + 182.) + 32.);
        }
        let pages = s.pages();
        page = page.child(label(
            x,
            start + 18.,
            right - 119.,
            format!("Мои предметы · {}", items.len()),
            16.,
            MED,
            WHITE,
        ));
        if pages > 1 {
            page = page.child(label(
                x + right - 119.,
                start + 18.,
                47.,
                format!("{}/{}", s.page + 1, pages),
                13.,
                REG,
                MUTED,
            ));
            if s.page > 0 {
                page = page.child(round(
                    "wardrobe-prev",
                    x + right - 70.,
                    start + 2.,
                    32.,
                    "left",
                    wear(Wear::Page(s.page - 1)),
                    cx,
                ));
            }
            if s.page + 1 < pages {
                page = page.child(round(
                    "wardrobe-next",
                    x + right - 32.,
                    start + 2.,
                    32.,
                    "right",
                    wear(Wear::Page(s.page + 1)),
                    cx,
                ));
            }
        }
        start += 47.;
        let cols = s.per_page() / 2;
        let cw = (right - 12. * (cols - 1) as f32) / cols as f32;
        let ch = if s.slot.is_background() {
            (cw * 0.50).clamp(91., 173.)
        } else {
            cw.clamp(85., 155.)
        };
        let mut bottom = start;
        for (n, item) in items
            .into_iter()
            .skip(s.page * s.per_page())
            .take(s.per_page())
            .enumerate()
        {
            let l = x + (n % cols) as f32 * (cw + 12.);
            let t = start + (n / cols) as f32 * (ch + 48.);
            let selected = Some(item.id) == s.preview_id(item.slot);
            let current = Some(item.id) == active;
            let mut card = rect(l, t, cw, ch + 34.);
            let mut tile = rect(0., 0., cw, ch)
                .rounded(px(13.))
                .overflow_hidden()
                .bg(rgb(PANEL));
            let (iw, ih) = if s.slot.is_background() {
                (cw, ch)
            } else {
                let side = (ch - 20.).min(cw - 20.);
                (side, side)
            };
            tile = if let Some(image) =
                media(item, iw, ih, if s.slot.is_background() { 13. } else { 9. })
            {
                tile.child(rect((cw - iw) / 2., (ch - ih) / 2., iw, ih).child(image))
            } else {
                tile.child(glyph(cw / 2. - 12., ch / 2., symbol(item.slot), 24., MUTED))
            };
            let edge = rect(0., 0., cw, ch)
                .rounded(px(13.))
                .border_color(rgb(if selected { WHITE } else { EDGE }));
            tile = tile.child(if selected {
                edge.border_2()
            } else {
                edge.border_1()
            });
            if current {
                tile = tile.child(
                    rect(9., 9., 24., 24.)
                        .rounded(px(12.))
                        .bg(rgba(0x141414df))
                        .child(glyph(5., 12., "check", 14., WHITE)),
                );
            }
            card = card.child(tile).child(label(
                1.,
                ch + 17.,
                cw - 3.,
                item.name.clone(),
                14.,
                MED,
                if selected { WHITE } else { SOFT },
            ));
            page = page.child(
                click(
                    format!("wardrobe-item-{}", item.id),
                    card,
                    wear(Wear::Select(item.slot, item.id)),
                    cx,
                )
                .hover(|d| d.opacity(0.82)),
            );
            bottom = t + ch + 34.;
        }
        if let Some(note) = s.message {
            page = page.child(rect(x, bottom + 7., right, 44.).child(font(note, 14., REG, SOFT)));
            bottom += 51.;
        }
        (page, end.max(bottom) + 28.)
    }
}

fn primary(
    id: &'static str,
    x: f32,
    y: f32,
    w: f32,
    title: &'static str,
    cmd: Wear,
    cx: &mut Cx,
) -> Button {
    click(
        id,
        rect(x, y, w, 40.)
            .rounded(px(11.))
            .bg(rgb(WHITE))
            .flex()
            .items_center()
            .justify_center()
            .child(font(title, 14., BOLD, BG)),
        wear(cmd),
        cx,
    )
    .hover(|s| s.bg(rgb(BRIGHT)))
}

fn media(item: &Item, w: f32, h: f32, r: f32) -> Option<Stateful<Img>> {
    #[cfg(feature = "previews")]
    if item.art.poster.is_none() {
        if item.id == 6 {
            return Some(art::framed(img("cat.svg"), w, h, r).id("try-on-6"));
        }
        let key = match item.id {
            1 => "gta",
            2 | 12 => "cyberpunk",
            3 | 7 | 11 => "hollow-knight",
            4 | 10 => "rdr2",
            5 | 13 => "alan-wake",
            _ => return None,
        };
        let kind = if item.slot == Slot::Avatar {
            Face
        } else {
            Small
        };
        return Some(picture(key, kind, w, h, r).id(format!("try-on-{}", item.id)));
    }
    photo(&item.art, false, w, h, r, format!("try-on-{}", item.id))
}

fn photo(art: &Artwork, motion: bool, w: f32, h: f32, r: f32, id: String) -> Option<Stateful<Img>> {
    let url = art.poster.as_ref().or(art.animation.as_ref())?;
    let still = (url.clone(), false);
    let animated = art
        .animation
        .as_ref()
        .filter(|_| motion)
        .map(|p| (p.clone(), true));
    Some(
        art::framed(
            img(move |window: &mut Window, cx: &mut App| {
                if let Some(key) = &animated {
                    match cached(key, window, cx) {
                        Some(Ok(image)) => return Some(Ok(image)),
                        // Avoid fetching the same URL twice while its initial
                        // decode is pending. A failed animation can still
                        // fall back to decoding a single frame.
                        None if key.0 == still.0 => return None,
                        _ => {}
                    }
                }
                cached(&still, window, cx)
            }),
            w,
            h,
            r,
        )
        .id(id),
    )
}

fn item_path(url: &str) -> Option<&str> {
    let path = url.strip_prefix("https://shared.fastly.steamstatic.com")?;
    let item = path.strip_prefix("/community_assets/images/")?;
    dash_cm::wardrobe::image(item)?;
    Some(path)
}

type Key = (String, bool);

// Compact achievements, inventory items and sidebar avatars have a separate
// budget so a dense grid cannot evict the full-width artwork behind it.
const ICON_SIDE: u32 = 192;

fn small_art(url: &str) -> bool {
    url.starts_with("https://avatars.")
        || url.contains("/economy/image/")
        || url.contains("/public/images/")
        || url.contains("/community_assets/images/apps/")
        || url.contains("/steamcommunity/images/apps/")
}

#[derive(Default)]
struct PictureQueue<const LIMIT: usize> {
    keys: VecDeque<Key>,
    visible: usize,
}

impl<const LIMIT: usize> PictureQueue<LIMIT> {
    fn touch(&mut self, key: &Key) -> Result<Option<Key>, ImageCacheError> {
        // The front of the LRU is pinned for this draw. Otherwise a single
        // tile over the limit evicts the entire visible set on every frame.
        let pos = self.keys.iter().position(|k| k == key);
        if pos.is_some_and(|i| i < self.visible) {
            return Ok(None);
        }
        if self.visible >= LIMIT {
            return Err(ImageCacheError::Asset("steam-profile-frame-limit".into()));
        }
        let entry = pos
            .and_then(|i| self.keys.remove(i))
            .unwrap_or_else(|| key.clone());
        self.keys.push_front(entry);
        self.visible += 1;
        Ok(if self.keys.len() > LIMIT {
            self.keys.pop_back()
        } else {
            None
        })
    }

    fn clear(&mut self, out: &mut VecDeque<Key>) {
        self.visible = 0;
        out.append(&mut self.keys);
    }
}

#[derive(Default)]
struct Pictures {
    gallery: PictureQueue<2>,
    viewer: PictureQueue<2>,
    still: PictureQueue<48>,
    animated: PictureQueue<3>,
    icons: PictureQueue<160>,
}

impl gpui::Global for Pictures {}

impl Pictures {
    fn touch(&mut self, key: &Key) -> Result<Option<Key>, ImageCacheError> {
        if key.1 && key.0.contains("/ugc/") {
            self.gallery.touch(key)
        } else if key.1 {
            self.animated.touch(key)
        } else if small_art(&key.0) {
            self.icons.touch(key)
        } else {
            self.still.touch(key)
        }
    }

    fn next_frame(&mut self) -> VecDeque<Key> {
        // Keep only one warm grid when the user has scrolled past a dense
        // showcase. At peak 160 decoded 192×192 icons occupy at most 22.5 MiB.
        let warm = self.icons.visible.max(48);
        self.icons.visible = 0;
        self.gallery.visible = 0;
        self.viewer.visible = 0;
        self.still.visible = 0;
        self.animated.visible = 0;
        if self.icons.keys.len() > warm {
            self.icons.keys.split_off(warm)
        } else {
            VecDeque::new()
        }
    }
}

pub(super) fn begin_picture_frame(window: &mut Window, cx: &mut App) {
    if cx.try_global::<Pictures>().is_some() {
        for key in cx.global_mut::<Pictures>().next_frame() {
            evict::<false>(&key, window, cx);
        }
    }
}

fn evict<const FULL: bool>(key: &Key, window: &mut Window, cx: &mut App) {
    if let Some(Ok(image)) = window.get_asset::<Picture<FULL>>(key, cx) {
        cx.drop_image(image, Some(window));
    }
    cx.remove_asset::<Picture<FULL>>(key);
}

pub(super) fn clear_pictures(all: bool, keep_gallery: bool, window: &mut Window, cx: &mut App) {
    if !cx.try_global::<Pictures>().is_some_and(|cache| {
        !cache.animated.keys.is_empty()
            || !keep_gallery && !cache.gallery.keys.is_empty()
            || all
                && (!cache.still.keys.is_empty()
                    || !cache.icons.keys.is_empty()
                    || !cache.viewer.keys.is_empty())
    }) {
        return;
    }
    let cache = cx.global_mut::<Pictures>();
    let mut keys = VecDeque::new();
    let mut viewer = VecDeque::new();
    cache.animated.clear(&mut keys);
    if !keep_gallery {
        cache.gallery.clear(&mut keys);
    }
    if all {
        cache.viewer.clear(&mut viewer);
        cache.still.clear(&mut keys);
        cache.icons.clear(&mut keys);
    }
    for key in keys {
        evict::<false>(&key, window, cx);
    }
    for key in viewer {
        evict::<true>(&key, window, cx);
    }
}

pub(super) fn cached(
    key: &Key,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
    image_asset::<false>(key, window, cx)
}

// Keep at most two full-sized photos outside the small showcase tile cache.
pub(super) fn cached_photo(
    key: &Key,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
    image_asset::<true>(key, window, cx)
}

fn image_asset<const FULL: bool>(
    key: &Key,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
    let cache = cx.default_global::<Pictures>();
    let replaced = if FULL {
        cache.viewer.touch(key)
    } else {
        cache.touch(key)
    };
    match replaced {
        Ok(Some(old)) => evict::<FULL>(&old, window, cx),
        Ok(None) => {}
        Err(error) => return Some(Err(error)),
    }
    window.use_asset::<Picture<FULL>>(key, cx)
}

// Only public, shared catalog assets. User uploads, avatars and signed
// URLs are never persisted by the profile viewer.
fn badge_path(path: &str) -> bool {
    if path.starts_with("/public/images/badges/") || path.starts_with("/economy/image/") {
        return true;
    }
    path.strip_prefix("/community_assets/images/items/")
        .or_else(|| path.strip_prefix("/steamcommunity/images/items/"))
        .and_then(|item| item.split_once('/'))
        .is_some_and(|(app, icon)| {
            app.parse::<u32>().is_ok_and(|id| id > 0)
                && icon.rsplit_once('.').is_some_and(|(name, _)| {
                    name.len() == 40 && name.bytes().all(|c| c.is_ascii_hexdigit())
                })
        })
}

struct Picture<const FULL: bool>;

impl<const FULL: bool> Asset for Picture<FULL> {
    type Source = Key;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;
    fn load(
        (key, motion): Self::Source,
        _cx: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        #[cfg(test)]
        let sample = _cx
            .try_global::<tests::PortraitSamples>()
            .and_then(|samples| samples.0.get(&key))
            .cloned();
        async move {
            let fail = || ImageCacheError::Asset("steam-profile-item".into());
            let limit = if key.contains("/ugc/") { 10 } else { 6 } * 1024 * 1024;
            let (host, path) = item_path(&key)
                .map(|path| ("shared.fastly.steamstatic.com", path))
                .or_else(|| crate::profile::showcases::media_source(&key))
                .ok_or_else(fail)?;
            let shared = !FULL && !motion && badge_path(path);
            #[cfg(test)]
            if let Some(bytes) = sample {
                return decode(&bytes, motion, small_art(&key)).ok_or_else(fail);
            }
            #[cfg(any(test, feature = "previews"))]
            if cfg!(test)
                || !(shared
                    || !FULL
                        && !motion
                        && path.contains("/steam/apps/")
                        && path.ends_with("capsule_184x69.jpg"))
                || std::env::var("DASH_PREVIEW_SHELF").as_deref() != Ok("public")
            {
                return Err(fail());
            }
            let fetch = || {
                crate::native::fetch_progress(host, path, false, Some(limit + 1), |_| {})
                    .filter(|b| b.len() <= limit)
                    .ok_or_else(fail)
            };
            let render = |bytes: &[u8]| {
                if FULL {
                    decode_size(bytes, motion, (1920, 1440)).ok_or_else(fail)
                } else {
                    decode(bytes, motion, small_art(&key)).ok_or_else(fail)
                }
            };
            if shared {
                crate::art::cached_badge(&key, fetch, render)
            } else {
                render(&fetch()?)
            }
        }
    }
}

fn decode(bytes: &[u8], motion: bool, icon: bool) -> Option<Arc<RenderImage>> {
    decode_size(
        bytes,
        motion,
        if icon {
            (ICON_SIDE, ICON_SIDE)
        } else {
            (960, 540)
        },
    )
}

fn decode_size(
    bytes: &[u8],
    motion: bool,
    (width, height): (u32, u32),
) -> Option<Arc<RenderImage>> {
    use image::{AnimationDecoder, ImageDecoder, ImageFormat, ImageReader};
    use std::io::Cursor;
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(3840);
    limits.max_image_height = Some(2400);
    limits.max_alloc = Some(40 * 1024 * 1024);
    match reader.format()? {
        ImageFormat::Gif if motion => {
            let mut codec = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?;
            codec.set_limits(limits.clone()).ok()?;
            let (w, h) = codec.dimensions();
            if w <= 1024 && h <= 640 {
                return animated(codec.into_frames());
            }
        }
        ImageFormat::WebP if motion => {
            let mut codec = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
            codec.set_limits(limits.clone()).ok()?;
            let (w, h) = codec.dimensions();
            if codec.has_animation() && w <= 1024 && h <= 640 {
                return animated(codec.into_frames());
            }
        }
        ImageFormat::Png if motion => {
            let mut codec = image::codecs::png::PngDecoder::new(Cursor::new(bytes)).ok()?;
            codec.set_limits(limits.clone()).ok()?;
            let (w, h) = codec.dimensions();
            if codec.is_apng().ok()? && w <= 1024 && h <= 640 {
                return animated(codec.apng().ok()?.into_frames());
            }
        }
        ImageFormat::Gif | ImageFormat::WebP | ImageFormat::Png | ImageFormat::Jpeg => {}
        _ => return None,
    }
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let mut pixels = if decoded.width() > width || decoded.height() > height {
        decoded.thumbnail(width, height)
    } else {
        decoded
    }
    .into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

fn animated(frames: image::Frames<'_>) -> Option<Arc<RenderImage>> {
    const BYTES: usize = 16 * 1024 * 1024;
    let mut kept = Vec::<(image::RgbaImage, u32)>::new();
    let mut step = 1;
    for (n, frame) in frames.enumerate() {
        // Never loop a truncated clip. Overlong streams use the still fallback.
        if n >= 240 {
            return None;
        }
        let frame = frame.ok()?;
        let delay = std::time::Duration::from(frame.delay())
            .as_millis()
            .clamp(16, 60_000) as u32;
        let mut pixels = frame.into_buffer();
        if pixels.is_empty()
            || kept
                .first()
                .is_some_and(|(p, _)| p.dimensions() != pixels.dimensions())
        {
            return None;
        }
        let limit = (BYTES / pixels.len()).min(90);
        if limit < 2 {
            return None;
        }
        // Thin out long animations uniformly while retaining their timing.
        if kept.len() == limit && n % step == 0 {
            let mut merged = Vec::with_capacity(limit.div_ceil(2));
            let mut iter = kept.into_iter();
            while let Some((image, ms)) = iter.next() {
                merged.push((image, ms + iter.next().map_or(0, |f| f.1)));
            }
            kept = merged;
            step *= 2;
        }
        if n % step != 0 {
            kept.last_mut()?.1 += delay;
            continue;
        }
        for pixel in pixels.pixels_mut() {
            pixel.0.swap(0, 2)
        }
        kept.push((pixels, delay));
    }
    let data: Vec<_> = kept
        .into_iter()
        .map(|(pixels, ms)| {
            image::Frame::from_parts(pixels, 0, 0, image::Delay::from_numer_denom_ms(ms, 1))
        })
        .collect();
    (!data.is_empty()).then(|| Arc::new(RenderImage::new(data)))
}

#[cfg(test)]
mod tests {
    use super::{decode, item_path, Pictures};

    #[test]
    fn only_public_badge_catalog_art_uses_persistent_slots() {
        let hash = "a".repeat(40);
        for path in [
            "/public/images/badges/service/5.png",
            "/economy/image/abc/96fx96f",
            &format!("/community_assets/images/items/23/{hash}.PNG"),
        ] {
            assert!(super::badge_path(path));
        }
        for path in [
            "/ugc/42/file",
            "/community_assets/images/items/23/wallpaper.jpg",
            &format!("/{hash}_full.jpg"),
            &format!("/ugc/23/{hash}.png"),
        ] {
            assert!(!super::badge_path(path));
        }
    }

    fn check_motion(bytes: &[u8]) {
        let moving = decode(bytes, true, false).unwrap();
        let still = decode(bytes, false, false).unwrap();
        assert_eq!(moving.frame_count(), 2);
        assert_eq!(still.frame_count(), 1);
        assert_eq!(moving.as_bytes(0), still.as_bytes(0));
        assert_eq!(moving.as_bytes(0).unwrap(), [0, 0, 255, 255]);
        assert_eq!(moving.as_bytes(1).unwrap(), [255, 0, 0, 255]);
        assert_eq!(std::time::Duration::from(moving.delay(0)).as_millis(), 80);
    }

    fn gif() -> Vec<u8> {
        let mut bytes = vec![];
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            encoder
                .encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(1, 1, image::Rgba(color)),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(80, 1),
                ))
                .unwrap();
        }
        drop(encoder);
        bytes
    }

    #[test]
    fn gif_avatar_uses_frame_delays_and_a_still_for_reduced_motion() {
        check_motion(&gif());
    }

    fn apng() -> Vec<u8> {
        // Two 3x3 RGBA frames with a transparent center. Red for 120 ms,
        // then half-transparent blue for 90 ms, both with SOURCE blending.
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode(concat!(
                "iVBORw0KGgoAAAANSUhEUgAAAAMAAAADCAYAAABWKLW/AAAACGFjVEwAAAACAAAAAPONk3AAAAAa",
                "ZmNUTAAAAAAAAAADAAAAAwAAAAAAAAAAAAwAZAAAPJSlKwAAADJJREFUeAEBJwDY/wD/AAD//wAA",
                "//8AAP8A/wAA/wAAAAD/AAD/AP8AAP//AAD//wAA/zb+D/GRaULvAAAAGmZjVEwAAAABAAAAAwAA",
                "AAMAAAAAAAAAAAAJAGQAAG8HwI8AAAA2ZmRBVAAAAAJ4AQEnANj/AAAA/4AAAP+AAAD/gAAAAP+A",
                "AAAAAAAA/4AAAAD/gAAA/4AAAP+A348L+YnhmY0AAAAASUVORK5CYII=",
            ))
            .unwrap()
    }

    #[test]
    fn apng_frame_preserves_transparency_and_variable_frame_timing() {
        use std::time::Duration;
        let bytes = apng();
        let clip = decode(&bytes, true, false).unwrap();
        assert_eq!(clip.frame_count(), 2);
        assert_eq!(decode(&bytes, false, false).unwrap().frame_count(), 1);
        assert_eq!(&clip.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
        assert_eq!(&clip.as_bytes(1).unwrap()[..4], &[255, 0, 0, 128]);
        assert_eq!(clip.as_bytes(1).unwrap()[19], 0);
        for (elapsed, index, wait) in [
            (0, 0, 120),
            (119, 0, 1),
            (120, 1, 90),
            (210, 0, 120),
            (22_202, 1, 58),
        ] {
            assert_eq!(
                super::portrait::frame_at(&clip, Duration::from_millis(elapsed)),
                (index, Duration::from_millis(wait))
            );
        }
    }

    pub(super) struct PortraitSamples(pub(super) std::collections::HashMap<String, Vec<u8>>);
    impl gpui::Global for PortraitSamples {}

    #[gpui::test]
    fn steam_profile_paints_avatar_and_frame_on_their_own_deadlines(cx: &mut gpui::TestAppContext) {
        use super::{Artwork, Launcher, Picture, Slot, P};
        use std::{
            cell::Cell,
            rc::Rc,
            time::{Duration, Instant},
        };
        let avatar = Artwork::from_paths(
            Slot::Avatar,
            "items/7/face.gif",
            "items/7/face.jpg",
            [""; 2],
            [""; 2],
        );
        let frame = Artwork::from_paths(
            Slot::Frame,
            "items/7/loop.png",
            "items/7/still.png",
            [""; 2],
            [""; 2],
        );
        let face_key = (avatar.animation.clone().unwrap(), true);
        let frame_key = (frame.animation.clone().unwrap(), true);
        cx.update(|cx| {
            cx.set_global(PortraitSamples(
                [(face_key.0.clone(), gif()), (frame_key.0.clone(), apng())].into(),
            ))
        });
        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = crate::runtime::Runtime::preview();
            let id = 0x0110_0001_ffff_fffe;
            app.rt.steam.id = Some(id);
            app.rt.decorations.set_test_portrait(id, avatar, frame);
            app.page = P::SteamProfile;
            app.motion = true;
            app
        });
        ui.update(|w, _| w.activate_window());
        ui.run_until_parked();
        let draw = |ui: &mut gpui::VisualTestContext| {
            ui.update(|w, cx| w.draw(cx).clear(cx));
            ui.run_until_parked();
        };
        draw(ui);
        draw(ui);
        let (face, frame) = ui.update(|w, cx| {
            assert!(w.is_window_active());
            let face = w
                .get_asset::<Picture<false>>(&face_key, cx)
                .unwrap()
                .unwrap();
            let frame = w
                .get_asset::<Picture<false>>(&frame_key, cx)
                .unwrap()
                .unwrap();
            assert!(w.has_image_frame_atlas_entry(face.id, 0));
            assert!(w.has_image_frame_atlas_entry(frame.id, 0));
            assert!(!w.has_image_frame_atlas_entry(face.id, 1));
            assert!(!w.has_image_frame_atlas_entry(frame.id, 1));
            (face.id, frame.id)
        });
        let wakes = Rc::new(Cell::new(0));
        let _watch = ui.update(|_, cx| {
            let wakes = wakes.clone();
            cx.observe(&app, move |_, _| wakes.set(wakes.get() + 1))
        });
        ui.executor().advance_clock(Duration::from_millis(80));
        ui.run_until_parked();
        assert!(wakes.replace(0) > 0);
        draw(ui);
        ui.update(|w, _| {
            assert!(w.has_image_frame_atlas_entry(face, 1));
            assert!(!w.has_image_frame_atlas_entry(frame, 1));
        });
        ui.executor().advance_clock(Duration::from_millis(40));
        ui.run_until_parked();
        assert!(wakes.get() > 0);
        draw(ui);
        ui.update(|w, cx| {
            assert!(w.has_image_frame_atlas_entry(frame, 1));
            cx.set_reduce_motion(true);
        });
        draw(ui);
        ui.update(|w, _| {
            assert!(!w.has_image_frame_atlas_entry(frame, 1));
            assert!(!w.has_image_frame_atlas_entry(face, 1));
        });
    }

    #[test]
    fn webp_avatar_uses_real_animation_frames_and_a_still_for_reduced_motion() {
        // Wrap two lossless single-pixel WebP images in an animated RIFF.
        fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], bytes: &[u8]) {
            out.extend(tag);
            out.extend((bytes.len() as u32).to_le_bytes());
            out.extend(bytes);
            if bytes.len() % 2 == 1 {
                out.push(0);
            }
        }
        let mut webp = b"WEBP".to_vec();
        chunk(&mut webp, b"VP8X", &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        chunk(&mut webp, b"ANIM", &[0; 6]);
        for color in [[255, 0, 0], [0, 0, 255]] {
            let mut payload = vec![];
            image::codecs::webp::WebPEncoder::new_lossless(&mut payload)
                .encode(&color, 1, 1, image::ExtendedColorType::Rgb8)
                .unwrap();
            let mut frame = vec![0; 16];
            frame[12] = 80;
            frame[15] = 2;
            frame.extend(&payload[12..]);
            chunk(&mut webp, b"ANMF", &frame);
        }
        let mut bytes = vec![];
        chunk(&mut bytes, b"RIFF", &webp);
        check_motion(&bytes);
    }

    #[test]
    fn long_profile_animations_keep_the_full_loop_within_the_frame_budget() {
        let sequence = |count: u8| {
            image::Frames::new(Box::new((0..count).map(|i| {
                Ok(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(1, 1, image::Rgba([i, 0, 0, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(40, 1),
                ))
            })))
        };
        let clip = super::animated(sequence(220)).unwrap();
        let count = clip.frame_count();
        assert!(count <= 90);
        assert!(clip.as_bytes(count - 1).unwrap()[2] > 210);
        let total: u128 = (0..count)
            .map(|i| std::time::Duration::from(clip.delay(i)).as_millis())
            .sum();
        assert_eq!(total, 220 * 40);
        assert!(super::animated(sequence(241)).is_none());
    }

    #[test]
    fn wardrobe_cache_keeps_only_recent_pictures_and_separates_motion() {
        let mut cache = Pictures::default();
        for i in 0..48 {
            assert!(cache.touch(&(i.to_string(), false)).unwrap().is_none());
        }
        for i in 0..3 {
            assert!(cache.touch(&(i.to_string(), true)).unwrap().is_none());
        }
        assert!(cache.touch(&("3".into(), true)).is_err());
        assert!(cache.touch(&("48".into(), false)).is_err());
        assert!(cache.next_frame().is_empty());
        assert!(cache.touch(&("0".into(), true)).unwrap().is_none());
        assert_eq!(
            cache.touch(&("3".into(), true)).unwrap(),
            Some(("1".into(), true))
        );
        assert_eq!(
            cache.touch(&("48".into(), false)).unwrap(),
            Some(("0".into(), false))
        );
        assert_eq!(cache.animated.keys.len(), 3);
        assert_eq!(cache.still.keys.len(), 48);
        for id in 0..3 {
            let result = cache.touch(&(
                format!("https://images.steamusercontent.com/ugc/{id}"),
                true,
            ));
            assert_eq!(result.is_ok(), id < 2);
        }
        assert_eq!(cache.gallery.keys.len(), 2);
        assert_eq!(cache.animated.keys.len(), 3);
    }

    #[test]
    fn dense_profile_keeps_visible_badges_and_art_without_cyclic_eviction() {
        let mut cache = Pictures::default();
        let icon = |id| {
            (
                format!("https://community.fastly.steamstatic.com/public/images/badges/{id}.png"),
                false,
            )
        };
        let poster = (
            "https://images.steamusercontent.com/ugc/42".to_owned(),
            false,
        );
        for _ in 0..4 {
            assert!(cache.next_frame().is_empty());
            assert!(cache.touch(&poster).unwrap().is_none());
            for id in 0..160 {
                assert!(cache.touch(&icon(id)).unwrap().is_none());
            }
            assert!(cache.touch(&icon(160)).is_err());
            assert!(cache.touch(&icon(12)).unwrap().is_none());
            assert_eq!(cache.icons.keys.len(), 160);
            assert_eq!(cache.still.keys.len(), 1);
        }
        assert!(cache.next_frame().is_empty());
        assert!(cache.touch(&icon(0)).unwrap().is_none());
        assert_eq!(cache.next_frame().len(), 112);
        assert_eq!(cache.icons.keys.len(), 48);
        assert!(cache.icons.keys.contains(&icon(0)));
        assert!(cache.still.keys.contains(&poster));
    }

    #[test]
    fn dense_grid_caps_icon_pixels_without_reducing_full_width_art() {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(512, 256)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        let icon = decode(out.get_ref(), false, true).unwrap();
        let banner = decode(out.get_ref(), false, false).unwrap();
        assert_eq!(icon.as_bytes(0).unwrap().len(), 192 * 96 * 4);
        assert_eq!(banner.as_bytes(0).unwrap().len(), 512 * 256 * 4);
    }

    #[test]
    fn large_photo_keeps_more_detail_than_the_showcase_budget() {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1440, 810)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        let photo = super::decode_size(out.get_ref(), false, (1920, 1440)).unwrap();
        let tile = decode(out.get_ref(), false, false).unwrap();
        assert_eq!(photo.as_bytes(0).unwrap().len(), 1440 * 810 * 4);
        assert_eq!(tile.as_bytes(0).unwrap().len(), 960 * 540 * 4);
    }

    #[test]
    fn wardrobe_only_fetches_item_images_on_the_steam_cdn() {
        let host = "https://shared.fastly.steamstatic.com";
        let root = format!("{host}/community_assets/images/items/");
        assert_eq!(
            item_path(&format!("{root}42/art_small.gif")),
            Some("/community_assets/images/items/42/art_small.gif")
        );
        for path in [
            "1/a.svg",
            "1/a.png?x=3",
            "1/evil/../a.gif",
            "1/foo%2fbar.png",
            "+42/a.png",
            "0/a.png",
            "1/ä.gif",
        ] {
            assert!(item_path(&format!("{root}{path}")).is_none());
        }
        assert!(item_path(&format!(
            "{host}.invalid/community_assets/images/items/42/a.png"
        ))
        .is_none());
        assert!(item_path(
            "http://shared.fastly.steamstatic.com/community_assets/images/items/42/a.png"
        )
        .is_none());
        assert!(decode(b"<svg><script>void(0)</script></svg>", false, false).is_none());
    }

    #[test]
    fn wardrobe_checks_bitmap_dimensions_before_allocating() {
        for w in [30, 3850] {
            let mut out = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgba8(w, 1)
                .write_to(&mut out, image::ImageFormat::Png)
                .unwrap();
            assert_eq!(decode(out.get_ref(), false, false).is_some(), w == 30);
        }
    }
}
