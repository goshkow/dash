use super::*;

// Xbox's registered "cover" is the square package icon. Per-game overrides and
// optional .dash files still take precedence independently for each slot.
pub(super) fn local_art_fallback(g: &Game, kind: art::Kind) -> bool {
    let files = g.key.starts_with("files-");
    if g.custom_art(kind) || !(g.key == "custom" || g.key.starts_with("xbox-") || files) {
        return false;
    }
    if g.store != Store::Local
        && !g
            .sources
            .iter()
            .any(|s| matches!(s.target, Target::File(_) | Target::Xbox(_)))
    {
        return false;
    }
    let slot = match kind {
        Cover => 0,
        Hero | Small | Soft | Ambient | Feature => 1,
        Logo | MistLogo => 2,
        AppIcon(_) => return true,
        _ => return false,
    };
    !files || !art::local_icons::has_file(g.key, slot)
}

pub(super) fn local_game_icon(g: &Game, side: f32, radius: f32) -> AnyElement {
    let kind = AppIcon(g.steam);
    if g.custom_art(kind) {
        return picture(g.library_art(kind), kind, side, side, radius).into_any_element();
    }
    let placeholder = move || {
        div()
            .size(px(side))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("game", side * 0.74, SOFT))
            .into_any_element()
    };
    match art::local_icons::picture(g, side, radius) {
        Some(image) => image.with_fallback(placeholder).into_any_element(),
        None => placeholder(),
    }
}

pub(super) fn local_background(g: &Game, w: f32, h: f32, r: f32) -> Div {
    rect(0., 0., w, h)
        .rounded(px(r))
        .overflow_hidden()
        .bg(linear_gradient(
            145.,
            linear_color_stop(rgb(0x33363c), 0.),
            linear_color_stop(rgb(0x18191c), 1.),
        ))
        .child(fade(w, h, 60., 0x00000000, (g.color << 8) | 0x35, 1.))
}

// Fit the actual typeface at layout time. Image loading never owns or hides
// this text, including on the home thumbnails where there is no other title.
#[derive(gpui::IntoElement)]
struct LocalTitle {
    text: SharedString,
    w: f32,
    h: f32,
    cap: f32,
    centered: bool,
}

impl gpui::RenderOnce for LocalTitle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            text,
            w,
            h,
            cap,
            centered,
        } = self;
        let mut face = gpui::font("Segoe UI");
        face.weight = BOLD;
        let line = |size: f32| (size * 1.22).ceil();
        let mut size = cap.min(h / 1.22).floor().max(8.);
        while size > 8. {
            let mut wrap = cx.text_system().line_wrapper(face.clone(), px(size));
            let rows = (h / line(size)) as usize;
            let breaks = wrap
                .wrap_line(
                    &[LineFragment::text(&text)],
                    px((w - 2.).max(1.)),
                    IndentAdjustment::NoIndent,
                )
                .take(rows)
                .count();
            if breaks < rows {
                break;
            }
            size = (size * 0.92).floor().max(8.);
        }
        font(text, size, BOLD, WHITE)
            .w(px(w))
            .line_height(px(line(size)))
            .whitespace_normal()
            .when(centered, |d| d.text_align(TextAlign::Center))
    }
}

pub(super) fn local_mark(g: &Game, w: f32, h: f32, centered: bool) -> Div {
    let compact = centered && w < 65.;
    let side = if compact {
        w.min(h) * 0.74
    } else if centered {
        (w * 0.48).min(h * 0.46)
    } else {
        (w * 0.23).min(h * 0.83)
    }
    .min(108.)
    .round();
    let gap = (side * 0.19).round();
    let mut group = div()
        .w(px(w))
        .h(px(h))
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .when(centered, |d| d.flex_col())
        .gap(px(gap))
        .child(local_game_icon(g, side, side * 0.17));
    // The tiny list-row portrait already has a title in the adjacent column.
    if !compact {
        let (width, height) = if centered {
            (w, h - side - gap)
        } else {
            (w - side - gap, h)
        };
        group = if centered && !local_art_fallback(g, Logo) {
            group.child(game_logo(g, width, height, true))
        } else {
            group.child(LocalTitle {
                text: display_text(g.title.clone()),
                w: width.max(1.),
                h: height.max(1.),
                cap: if centered {
                    (w * 0.115).min(23.)
                } else {
                    (h * 0.49).min(42.)
                },
                centered,
            })
        };
    }
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn local_art_fallback_respects_each_personal_slot_and_catalog_art() {
        let mut game = crate::fixtures::library().remove(0);
        game.store = Store::Local;
        game.key = "xbox-local-view-test";
        game.artwork = [None; 4];
        for kind in [Cover, Hero, Small, Logo, AppIcon(game.steam)] {
            assert!(local_art_fallback(&game, kind));
        }
        game.artwork = [Some("cover"), None, Some("logo"), Some("icon")];
        for kind in [Cover, Logo, MistLogo, AppIcon(game.steam)] {
            assert!(!local_art_fallback(&game, kind));
        }
        assert!(local_art_fallback(&game, Hero));
        game.artwork = [None; 4];
        game.key = art::register(
            "files-local-view-test".into(),
            [None, Some("hero.png".into()), None],
        );
        assert!(local_art_fallback(&game, Cover));
        assert!(local_art_fallback(&game, Logo));
        assert!(!local_art_fallback(&game, Small));
        for key in ["steam-123", "epic-catalog", "aw2"] {
            game.key = key;
            for kind in [Cover, Hero, Small, Logo] {
                assert!(!local_art_fallback(&game, kind));
            }
        }
    }
}
