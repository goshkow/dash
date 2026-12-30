use super::{decode_asset, has_art_detail, Kind, LocalFiles, Remote, ART_LIMIT, LINKS, MEDIA};
use crate::library::network::{app_url, cached_steam_art, checked_art, hashed_art, steam_art};
use image::DynamicImage;

fn steam_id(key: &str) -> Option<u32> {
    let (kind, id) = key.split_once('-')?;
    if !matches!(kind, "steam" | "release" | "pick" | "deal" | "gift") {
        return None;
    }
    id.parse().ok().filter(|&n| n != 0)
}

fn usable(buf: &[u8], slot: usize, game: bool) -> Option<DynamicImage> {
    let image = decode_asset(buf).ok()?;
    if slot == 2 || game {
        if slot != 2 && (image.width() < 96 || image.height() < 48) {
            return None;
        }
        if !has_art_detail(&image) {
            return None;
        }
    }
    Some(image)
}

fn links(key: &str) -> Remote {
    LINKS.read().unwrap().get(key).cloned().unwrap_or_default()
}

// Keep a usable small header in reserve, but never let it hide a full-size
// background. GPUI still caches each fitted size separately.
fn prefer_banner(image: DynamicImage, backup: &mut Option<DynamicImage>) -> Option<DynamicImage> {
    let size = |i: &DynamicImage| (i.width() > i.height(), i.width() as u64 * i.height() as u64);
    if image.width() >= 1200 && image.height() >= 360 && image.width() > image.height() {
        Some(image)
    } else {
        if backup.as_ref().is_none_or(|old| size(&image) > size(old)) {
            *backup = Some(image);
        }
        None
    }
}

struct Lookup {
    slot: usize,
    game: bool,
    large: bool,
    tried: Vec<String>,
    backup: Option<DynamicImage>,
}

impl Lookup {
    fn one(&mut self, url: &str) -> Option<DynamicImage> {
        if url.is_empty() || self.tried.iter().any(|u| u == url) {
            return None;
        }
        self.tried.push(url.to_owned());
        let image = checked_art(url, |buf| usable(buf, self.slot, self.game))?;
        if self.large {
            prefer_banner(image, &mut self.backup)
        } else {
            Some(image)
        }
    }

    fn list(&mut self, urls: &[String]) -> Option<DynamicImage> {
        for url in urls {
            if let Some(image) = self.one(url) {
                return Some(image);
            }
            // Ordered by publisher priority and resolution. A successfully
            // decoded small header cannot be improved by a smaller variant.
            if self.backup.is_some() {
                break;
            }
        }
        None
    }

    fn steam(&mut self, id: u32, card: &[String]) -> Option<DynamicImage> {
        let slot = self.slot;
        let cached = cached_steam_art(id);
        let fresh = cached.as_ref().is_some_and(|(_, fresh)| *fresh);
        let legacy = app_url(
            id,
            ["library_600x900.jpg", "library_hero.jpg", "logo.png"][slot],
        );
        // Keep the cheap path for small tiles and logos. A full-size hero
        // checks the catalog first so the legacy image cannot mask a 2x URL.
        if !self.large && !fresh {
            if let Some(image) = self.one(&legacy) {
                return Some(image);
            }
        }
        let index = if fresh { None } else { steam_art(id) }.or_else(|| cached.map(|(art, _)| art));
        if let Some(image) = index.as_ref().and_then(|art| self.list(&art.urls[slot])) {
            return Some(image);
        }
        if let Some(image) = self.one(&legacy) {
            return Some(image);
        }
        if slot == 1 {
            // A DLC can have a separate appid without its own library hero.
            // Follow only the declared parent and never recurse into its DLC.
            if let Some(parent) = index.as_ref().and_then(|art| art.parent) {
                let base = cached_steam_art(parent)
                    .map(|p| p.0)
                    .or_else(|| steam_art(parent));
                if let Some(image) = base
                    .as_ref()
                    .and_then(|art| self.list(&art.urls[1]))
                    .or_else(|| self.one(&app_url(parent, "library_hero.jpg")))
                {
                    return Some(image);
                }
            }
            if let Some(image) = self.list(card).or_else(|| self.backup.take()) {
                return Some(image);
            }
        }
        if let Some(image) = self
            .list(&hashed_art(id, slot))
            .or_else(|| self.backup.take())
        {
            return Some(image);
        }
        if slot == 1 {
            if let Some(image) = self
                .one(&app_url(id, "header.jpg"))
                .or_else(|| self.backup.take())
            {
                return Some(image);
            }
            if let Some(art) = index {
                return self.list(&art.urls[0]).or_else(|| self.backup.take());
            }
        }
        None
    }
}

pub(super) fn external_art(
    name: &'static str,
    kind: Kind,
    files: &LocalFiles,
) -> Option<DynamicImage> {
    let slot = match kind {
        Kind::Cover => 0,
        Kind::Logo | Kind::MistLogo => 2,
        _ => 1,
    };
    let id = steam_id(name);
    let game = id.is_some() || name.starts_with("epic-");
    let local = |file: &std::path::PathBuf| {
        usable(&super::local_bytes(file, ART_LIMIT)?, slot, game)
    };
    if let Some(image) = files[slot].as_ref().and_then(local) {
        return Some(image);
    }
    let source = links(name);
    let mut lookup = Lookup {
        slot,
        game,
        large: id.is_some() && kind == Kind::Hero,
        tried: Vec::new(),
        backup: None,
    };
    // Small cards use their branded capsule. For a full-screen background
    // prefer the separate library image sent in the same catalog response.
    let branded = name.starts_with("deal-") || name.starts_with("gift-");
    if !(lookup.large && branded) {
        if let Some(image) = lookup.list(&source[slot]) {
            return Some(image);
        }
    }
    let mut shared = Remote::default();
    if let Some(id) = id {
        if !name.starts_with("steam-") {
            let key = format!("steam-{id}");
            let local_file = MEDIA
                .read()
                .unwrap()
                .get(key.as_str())
                .and_then(|p| p[slot].clone());
            if let Some(image) = local_file.as_ref().and_then(local) {
                return Some(image);
            }
            shared = links(&key);
            if let Some(image) = lookup.list(&shared[slot]) {
                return Some(image);
            }
        }
        if let Some(image) = lookup.steam(id, &source[slot]) {
            return Some(image);
        }
    }
    if slot == 1 {
        // Epic products can publish only a tall image. Keep the hero slot
        // usable when the landscape URL is absent, damaged or expired.
        return files[0]
            .as_ref()
            .and_then(local)
            .or_else(|| lookup.list(&source[0]))
            .or_else(|| lookup.list(&shared[0]))
            .or(lookup.backup);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_landscape_only_steam_pick_supplies_the_library_and_deal_backgrounds() {
        let id = 3_900_011_111_u32;
        let urls = vec![app_url(id, "a/hero_2x.jpg"), app_url(id, "b/hero.jpg")];
        super::super::remote_choices(format!("pick-{id}"), [vec![], urls.clone(), vec![]]);
        let library = links(&format!("steam-{id}"));
        assert!(library[0].is_empty());
        assert_eq!(library[1], urls);
        assert_eq!(steam_id(&format!("deal-{id}")), Some(id));
    }

    #[test]
    fn an_epic_catalog_record_completes_local_art_without_losing_the_poster() {
        let key = super::super::remote(
            "epic-test-alt-art".into(),
            ["poster".into(), String::new(), String::new()],
        );
        for _ in 0..2 {
            super::super::complete_epic(key, ["alt", "wide", ""]);
        }
        let sources = links(key);
        assert_eq!(sources[0], ["poster", "alt"]);
        assert_eq!(sources[1], ["wide"]);
    }

    #[test]
    fn only_steam_card_keys_can_request_a_steam_background() {
        for name in ["steam-9", "pick-9", "release-9", "deal-9", "gift-9"] {
            assert_eq!(steam_id(name), Some(9));
        }
        for name in [
            "epic-deal-9",
            "deal-0",
            "release-9-other",
            "files-9",
            "custom",
        ] {
            assert_eq!(steam_id(name), None);
        }
    }

    #[test]
    fn full_size_background_beats_branded_thumbnail() {
        let mut backup = None;
        for (w, h) in [(616, 353), (460, 215), (600, 900)] {
            assert!(prefer_banner(DynamicImage::new_rgb8(w, h), &mut backup).is_none());
        }
        assert_eq!(backup.as_ref().unwrap().width(), 616);
        assert_eq!(
            prefer_banner(DynamicImage::new_rgb8(1920, 620), &mut backup)
                .unwrap()
                .width(),
            1920
        );
    }

    #[test]
    fn oversized_local_banner_falls_back_to_the_poster() {
        let temp = tempfile::tempdir().unwrap();
        let hero = temp.path().join("hero.png");
        let cover = temp.path().join("cover.png");
        DynamicImage::new_rgb8(320, 180).save(&hero).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&hero)
            .unwrap()
            .set_len(ART_LIMIT as u64 + 1)
            .unwrap();
        DynamicImage::new_rgb8(160, 240).save(&cover).unwrap();
        let image = external_art(
            "files-test-oversize-banner",
            Kind::Hero,
            &[Some(cover), Some(hero), None],
        )
        .unwrap();
        assert_eq!(image.width(), 160);
    }

    #[test]
    fn a_blank_epic_banner_uses_the_local_poster_without_network() {
        let temp = tempfile::tempdir().unwrap();
        let hero = temp.path().join("hero.png");
        let cover = temp.path().join("cover.png");
        DynamicImage::new_rgb8(320, 180).save(&hero).unwrap();
        let bitmap = image::RgbImage::from_fn(160, 240, |x, _| image::Rgb([x as u8, 16, 24]));
        bitmap.save(&cover).unwrap();
        let image = external_art(
            "epic-test-local-banner",
            Kind::Hero,
            &[Some(cover), Some(hero), None],
        )
        .unwrap();
        assert_eq!(image.width(), 160);
    }
}
