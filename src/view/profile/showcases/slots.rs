use super::{Item, Kind};

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Slot {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub(super) fn artwork(kind: Kind) -> bool {
    matches!(kind, Kind::Artwork | Kind::FeaturedArtwork)
}

pub(super) fn gallery(kind: Kind) -> bool {
    artwork(kind) || matches!(kind, Kind::Screenshots | Kind::Video)
}

pub(super) fn count_link(item: &Item) -> bool {
    item.app == 0 && item.image.is_empty() && item.title.starts_with('+')
}

// Steam serves letterboxed UGC. Reserve the actual frame before decoding so
// the whole profile keeps its scroll position as images arrive.
fn aspect(image: &str) -> Option<f32> {
    let fields = image.split_once('?')?.1;
    let dimension = |name| {
        fields.split('&').find_map(|field| {
            let (key, value) = field.split_once('=')?;
            if name != key {
                return None;
            }
            value.parse::<u16>().ok().filter(|n| *n > 0)
        })
    };
    let ratio = f32::from(dimension("imh")?) / f32::from(dimension("imw")?);
    (0.05..=3.).contains(&ratio).then_some(ratio)
}

fn photo(kind: Kind, width: f32, index: usize, item: &Item, side_y: &mut f32) -> Slot {
    let single = kind == Kind::FeaturedArtwork;
    let main = if single {
        width
    } else {
        (width * 0.83 - 7.).min(508.)
    };
    let primary = index == 0;
    let w = if primary {
        main
    } else {
        (width * 0.17).min(102.)
    };
    let ratio = aspect(&item.image).unwrap_or(if kind == Kind::Video {
        9. / 16.
    } else {
        358. / 506.
    });
    let h = if count_link(item) {
        57.
    } else {
        ((w - 2.) * ratio).round() + 2.
    };
    let (x, y) = if primary {
        (0., 0.)
    } else if single {
        (0., *side_y)
    } else {
        (main + 7., *side_y)
    };
    if !primary || single {
        *side_y += h + 11.;
    }
    Slot { x, y, w, h }
}

// Column counts and gaps are properties of the showcase, including when
// Steam only supplies a partial row. Hidden entries never stretch their peers.
fn slots(kind: Kind, width: f32, entries: &[&Item]) -> Vec<Slot> {
    use Kind::*;
    if gallery(kind) {
        let mut y = 0.;
        return entries
            .iter()
            .enumerate()
            .map(|(i, item)| photo(kind, width, i, item, &mut y))
            .collect();
    }
    let (cols, gap, row_gap, limit) = match kind {
        Achievements | RareAchievements => (7, width * 0.045, 5., 64.),
        Badges => (6, if width >= 610. { 26. } else { width * 0.04 }, 9., 80.),
        Items | Trades => (6, 5., 5., 98.),
        GameCollector => (4, 7., 7., 148.),
        Completionist => (if width < 400. { 1 } else { 2 }, 7., 12., width),
        Replay => (3, 7., 7., width),
        Guides => (if width < 440. { 1 } else { 2 }, 7., 7., width),
        Workshop => (5, 4., 4., width),
        Award => (
            ((width / 110.) as usize).clamp(1, entries.len().max(1)),
            0.,
            0.,
            width,
        ),
        _ => (1, 0., 9., width),
    };
    let w = ((width - gap * (cols - 1) as f32) / cols as f32).min(limit);
    let h = match kind {
        GameCollector => w * 56. / 148.,
        Completionist => w * 142. / 304. + 40.,
        Replay => w * 69. / 184. + 29.,
        Guides => 90.,
        Award => 110.,
        FavoriteGame | Review => 69.,
        Group => 157.,
        Guide | WorkshopCollection | Salien | Text | Other => 160.,
        _ => w,
    };
    (0..entries.len())
        .map(|i| Slot {
            x: (i % cols) as f32 * (w + gap),
            y: (i / cols) as f32 * (h + row_gap),
            w,
            h,
        })
        .collect()
}

pub(super) fn stat_size(kind: Kind, width: f32, count: usize) -> (usize, f32, f32) {
    if count == 0 {
        return (1, 0., 0.);
    }
    let (size, stride, min) = match kind {
        k if gallery(k) => (13., 24., 56.),
        Kind::Group => (22., 50., 82.),
        _ => {
            let size = if width >= 580. {
                34.
            } else if width >= 480. {
                30.
            } else if width >= 380. {
                26.
            } else {
                22.
            };
            (size, size * 1.72 + 3., 108.)
        }
    };
    let capacity = ((width / min) as usize).clamp(1, count);
    let rows = count.div_ceil(capacity);
    (count.div_ceil(rows), size, stride * rows as f32)
}

pub(super) struct Plan {
    pub slots: Vec<Slot>,
    pub backgrounds: Vec<Slot>,
    pub counters: Slot,
    pub notes: Slot,
    pub label: Option<Slot>,
    pub height: f32,
}

impl Plan {
    pub(super) fn new(
        kind: Kind,
        width: f32,
        entries: &[&Item],
        stats: usize,
        note_lines: impl FnOnce(f32) -> usize,
    ) -> Self {
        use Kind::*;
        let enclosed = matches!(
            kind,
            FavoriteGame | Review | Group | Guide | WorkshopCollection | Text | Other | Salien
        );
        let inset =
            if enclosed || matches!(kind, Achievements | RareAchievements | Workshop | Award) {
                8.
            } else {
                0.
            };
        let w = width - 2. * inset;
        let mut slots = slots(kind, w, entries);
        let mut backgrounds = Vec::new();
        let mut label = None;
        let mut top = inset;
        let mut notes = Slot {
            x: inset,
            w,
            ..Default::default()
        };
        let mut counters = Slot {
            x: 8.,
            w: width - 16.,
            ..Default::default()
        };
        let before = matches!(kind, GameCollector | Replay);
        let lead = matches!(kind, Group | Guide | WorkshopCollection) && slots.len() == 1;
        if gallery(kind) {
            counters.x = 0.;
            counters.w = slots.first().map_or(width, |s| s.w);
            notes.w = counters.w;
        } else if lead {
            notes.x += (w * 0.4).min(slots[0].h) + if kind == Group { 9. } else { 8. };
            notes.w = width - inset - notes.x;
            if kind == Group && notes.w >= 350. {
                counters.x = notes.x;
                counters.w = notes.w;
            }
        }
        let item_count = slots
            .last()
            .copied()
            .filter(|s| kind == Items && stats == 1 && width - s.x - s.w >= 170.);
        if let Some(last) = item_count {
            counters.x = last.x + last.w + 10.;
            counters.w = width - counters.x;
        }
        counters.h = stat_size(kind, counters.w, stats).2;
        if before && stats > 0 {
            counters.y = 8.;
            backgrounds.push(Slot {
                x: 0.,
                y: 0.,
                w: width,
                h: counters.h + 16.,
            });
            top += counters.h + 25.;
        }
        if kind == GameCollector && !slots.is_empty() {
            label = Some(Slot {
                x: 0.,
                y: top,
                w,
                h: 16.,
            });
            top += 24.;
        }
        let mut bottom = top;
        for slot in &mut slots {
            slot.x += inset;
            slot.y += top;
            bottom = bottom.max(slot.y + slot.h);
        }
        if !enclosed && inset > 0. && !slots.is_empty() {
            bottom += inset;
            backgrounds.push(Slot {
                x: 0.,
                y: 0.,
                w: width,
                h: bottom,
            });
        }
        notes.h = note_lines(notes.w) as f32 * 18.;
        if gallery(kind) {
            notes.y = if kind == FeaturedArtwork {
                bottom + 4.
            } else {
                slots.first().map_or(0., |s| s.y + s.h + 4.)
            };
            counters.y = notes.y + notes.h;
            bottom = bottom.max(counters.y + counters.h);
        } else if lead {
            notes.y = top
                + if kind == Group || entries[0].detail.is_empty() {
                    36.
                } else {
                    56.
                };
            let after_note = notes.y + notes.h + 5.;
            if counters.x > inset {
                counters.y = (bottom - counters.h).max(after_note);
            } else {
                counters.y = bottom.max(after_note);
            }
            bottom = bottom.max(counters.y + counters.h);
        } else {
            if matches!(kind, FavoriteGame | Review) && !slots.is_empty() {
                bottom += 22.;
            }
            if stats > 0 && !before {
                if let Some(last) = item_count {
                    counters.y = last.y + ((last.h - counters.h) / 2.).max(0.);
                    bottom = bottom.max(counters.y + counters.h);
                } else if enclosed {
                    counters.y = bottom;
                    bottom += counters.h;
                } else {
                    if !slots.is_empty() {
                        bottom += 9.;
                    }
                    counters.y = bottom + 8.;
                    backgrounds.push(Slot {
                        x: 0.,
                        y: bottom,
                        w: width,
                        h: counters.h + 16.,
                    });
                    bottom += counters.h + 16.;
                }
            }
            if notes.h > 0. {
                if !enclosed && bottom > 0. {
                    bottom += 9.;
                }
                notes.y = bottom;
                bottom += notes.h;
            }
        }
        if enclosed {
            bottom += inset;
            backgrounds.push(Slot {
                x: 0.,
                y: 0.,
                w: width,
                h: bottom,
            });
        }
        Self {
            slots,
            backgrounds,
            counters,
            notes,
            label,
            height: bottom,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;

    #[test]
    fn statistics_follow_the_steam_template_for_each_section() {
        let item = Item::default();
        let collection = Plan::new(GameCollector, 632., &[&item; 4], 3, |_| 0);
        let title = collection.label.unwrap();
        assert!(collection.counters.y + collection.counters.h <= title.y);
        assert!(title.y + title.h <= collection.slots[0].y);
        let favorite = Plan::new(FavoriteGame, 632., &[&item], 2, |_| 0);
        assert_eq!(favorite.slots[0].x, 8.);
        assert_eq!(favorite.counters.y, 8. + 69. + 22.);
        let achievement = Plan::new(Achievements, 632., &[&item; 7], 2, |_| 0);
        assert!(achievement.counters.y > achievement.backgrounds[0].h);
        let inventory = Plan::new(Items, 632., &[&item; 10], 1, |_| 0);
        assert!(inventory.counters.x > inventory.slots[9].x + inventory.slots[9].w);
        let compact = Plan::new(Items, 280., &[&item; 10], 1, |_| 0);
        assert!(compact.counters.y > compact.slots[9].y + compact.slots[9].h);
    }

    #[test]
    fn labels_and_notes_do_not_overlap_images_or_counters() {
        let item = Item::default();
        for width in [245., 393., 616., 632.] {
            let gallery = Plan::new(Screenshots, width, &[&item; 4], 3, |_| 2);
            let image = gallery.slots[0];
            assert_eq!(gallery.notes.y, image.y + image.h + 4.);
            assert!(gallery.notes.w <= gallery.slots[1].x);
            assert!(gallery.counters.y >= gallery.notes.y + gallery.notes.h);
            assert!(gallery.height >= gallery.counters.y + gallery.counters.h);
            let group = Plan::new(Group, width, &[&item], 4, |_| 6);
            assert!(group.counters.y >= group.notes.y + group.notes.h);
            assert!(group.height >= group.counters.y + group.counters.h);
            let text = Plan::new(Text, width, &[], 0, |_| 3);
            assert_eq!(text.height, 54. + 16.);
        }
    }

    #[test]
    fn community_grid_dimensions_and_partial_rows() {
        let item = Item::default();
        let games = slots(GameCollector, 632., &[&item; 5]);
        assert_eq!((games[0].w, games[0].h), (148., 56.));
        assert_eq!((games[4].x, games[4].y), (0., 63.));
        assert_eq!(slots(GameCollector, 632., &[&item])[0].w, 148.);
        assert_eq!(slots(Achievements, 616., &[&item; 8])[7].y, 69.);
        assert_eq!(slots(Badges, 632., &[&item; 7])[6].y, 89.);
        assert_eq!(slots(Items, 632., &[&item; 7])[6].y, 103.);
    }

    #[test]
    fn artwork_reserves_served_aspect_and_count_link() {
        let art = Item {
            image: "?imw=506&imh=358".into(),
            ..Default::default()
        };
        let thumb = Item {
            image: "?imh=70&imw=100".into(),
            ..Default::default()
        };
        let more = Item {
            title: "+ 12".into(),
            ..Default::default()
        };
        let grid = slots(Artwork, 632., &[&art, &thumb, &more]);
        assert_eq!((grid[0].w, grid[0].h), (508., 360.));
        assert_eq!((grid[1].x, grid[1].w, grid[1].h), (515., 102., 72.));
        assert_eq!((grid[2].y, grid[2].h), (83., 57.));
        assert_eq!(slots(FeaturedArtwork, 632., &[&art])[0].w, 632.);
        assert!(aspect("?imw=0&imh=20").is_none());
        assert!(aspect("?imw=1&imh=64000").is_none());
    }

    #[test]
    fn every_slot_fits_at_compact_and_full_widths() {
        let item = Item::default();
        for kind in [
            Artwork,
            FeaturedArtwork,
            Screenshots,
            Video,
            Workshop,
            WorkshopCollection,
            FavoriteGame,
            GameCollector,
            Completionist,
            Achievements,
            RareAchievements,
            Badges,
            Items,
            Trades,
            Text,
            Review,
            Guide,
            Guides,
            Group,
            Award,
            Replay,
            Salien,
            Other,
        ] {
            for width in [245., 393., 400., 440., 616., 632., 900.] {
                for count in [0, 1, 2, 4, 5, 24, 48] {
                    let grid = slots(kind, width, &vec![&item; count]);
                    assert_eq!(grid.len(), count);
                    for (i, slot) in grid.iter().enumerate() {
                        assert!(
                            slot.x >= 0.
                                && slot.y >= 0.
                                && slot.w > 0.
                                && slot.h > 0.
                                && slot.x + slot.w <= width + 0.01,
                            "{kind:?} {slot:?}"
                        );
                        for prev in &grid[..i] {
                            assert!(
                                slot.x + 0.01 >= prev.x + prev.w
                                    || slot.y + 0.01 >= prev.y + prev.h
                                    || slot.x + slot.w <= prev.x + 0.01
                                    || slot.y + slot.h <= prev.y + 0.01,
                                "{kind:?} {slot:?} {prev:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}
