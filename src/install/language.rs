//! Steam depot language preferences belong to the current DASH profile.
//! Codes are Steam API names, not store locale tags.
use crate::{
    library::{self, Prefs},
    model::Target,
    Launcher, D,
};
use std::path::Path;

pub(crate) const LANGUAGES: &[(&str, &str)] = &[
    ("russian", "Русский"),
    ("english", "Английский"),
    ("ukrainian", "Украинский"),
    ("polish", "Польский"),
    ("german", "Немецкий"),
    ("french", "Французский"),
    ("spanish", "Испанский"),
    ("latam", "Испанский (Лат. Ам.)"),
    ("portuguese", "Португальский"),
    ("brazilian", "Португ. (Бразилия)"),
    ("italian", "Итальянский"),
    ("turkish", "Турецкий"),
    ("japanese", "Японский"),
    ("koreana", "Корейский"),
    ("schinese", "Китайский (упр.)"),
    ("tchinese", "Китайский (трад.)"),
    ("arabic", "Арабский"),
    ("bulgarian", "Болгарский"),
    ("hungarian", "Венгерский"),
    ("vietnamese", "Вьетнамский"),
    ("dutch", "Нидерландский"),
    ("greek", "Греческий"),
    ("danish", "Датский"),
    ("indonesian", "Индонезийский"),
    ("malay", "Малайский"),
    ("norwegian", "Норвежский"),
    ("romanian", "Румынский"),
    ("thai", "Тайский"),
    ("finnish", "Финский"),
    ("czech", "Чешский"),
    ("swedish", "Шведский"),
];

type Language = (&'static str, &'static str);

fn supported(code: &str) -> Option<Language> {
    LANGUAGES.iter().copied().find(|&(key, _)| key == code)
}

pub(crate) fn manifest_language(value: &str) -> Option<&'static str> {
    let value = value.trim();
    LANGUAGES
        .iter()
        .find(|(code, _)| code.eq_ignore_ascii_case(value))
        .map(|&(code, _)| code)
}

pub(super) struct DepotPreference {
    app: Option<u32>,
    explicit: Option<Language>,
}

impl DepotPreference {
    // Called on the installation worker after checking the destination. Do
    // not inherit from a different copy, even if its app ID is identical.
    pub(super) fn resolve(&self, dir: &Path) -> &'static str {
        self.explicit
            .map(|(code, _)| code)
            .or_else(|| {
                self.app
                    .and_then(|id| library::installed_steam_language(dir, id))
            })
            .unwrap_or(LANGUAGES[0].0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Scope {
    profile: u64,
    pub game: Option<(usize, u32)>,
}
impl Scope {
    pub fn global(profile: u64) -> Self {
        Self {
            profile,
            game: None,
        }
    }
}

impl Prefs {
    fn preferred_language(&self, app: Option<u32>) -> Option<Language> {
        app.and_then(|id| self.steam_files_override.get(&id))
            .and_then(|code| supported(code))
            .or_else(|| supported(&self.steam_files_default))
            .or_else(|| self.english_games.then_some(LANGUAGES[1]))
    }

    pub(super) fn depot_preference(&self, target: &Target) -> DepotPreference {
        let app = if let Target::Steam(id) = target {
            Some(*id)
        } else {
            None
        };
        DepotPreference {
            app,
            explicit: self.preferred_language(app),
        }
    }

    pub fn steam_files(&self, app: Option<u32>) -> Language {
        self.preferred_language(app).unwrap_or(LANGUAGES[0])
    }

    pub fn steam_files_custom(&self, app: u32) -> bool {
        self.steam_files_override
            .get(&app)
            .is_some_and(|s| supported(s).is_some())
    }
}

impl Launcher {
    fn installed_language(&self, scope: Scope) -> Option<Language> {
        let (i, app) = scope.game?;
        let game = self.games.get(i)?;
        let copy = game.steam_copy_language.as_ref()?;
        if scope.profile != self.rt.profile_key
            || copy.app != app
            || !game
                .sources
                .iter()
                .any(|source| source.target == Target::Steam(app) && source.dir == copy.dir)
        {
            return None;
        }
        supported(copy.code)
    }

    pub(crate) fn scope_language(&self, scope: Scope) -> Language {
        self.rt
            .prefs
            .preferred_language(scope.game.map(|(_, id)| id))
            .or_else(|| self.installed_language(scope))
            .unwrap_or(LANGUAGES[0])
    }

    pub(crate) fn scope_language_label(&self, scope: Scope) -> String {
        let prefs = &self.rt.prefs;
        if prefs.preferred_language(None).is_none() {
            if let Some((_, name)) = self.installed_language(scope) {
                return format!("Как установлено в Steam  ·  {name}");
            }
        }
        format!("Как в настройках  ·  {}", prefs.steam_files(None).1)
    }

    pub(crate) fn language_scope(&self, i: usize) -> Option<Scope> {
        let game = self.games.get(i)?;
        let app = game.sources.iter().find_map(|source| match source.target {
            Target::Steam(id) if id != 0 => Some(id),
            _ => None,
        })?;
        self.visible(game).then_some(Scope {
            profile: self.rt.profile_key,
            game: Some((i, app)),
        })
    }

    pub(crate) fn choose_language(&mut self, scope: Scope, code: Option<&str>) {
        if self.popup != D::Languages(scope)
            || self.rt.loading
            || scope.profile != self.rt.profile_key
        {
            return;
        }
        if code.is_some_and(|s| supported(s).is_none()) {
            return;
        }
        if let Some((i, app)) = scope.game {
            if self.language_scope(i) != Some(scope) {
                return;
            }
            if let Some(value) = code {
                self.rt
                    .prefs
                    .steam_files_override
                    .insert(app, value.to_owned());
            } else {
                self.rt.prefs.steam_files_override.remove(&app);
            }
            self.popup = D::Sources(i);
        } else if let Some(value) = code {
            self.rt.prefs.steam_files_default = value.to_owned();
            self.rt.prefs.english_games = value == "english";
            self.popup = D::None;
        } else {
            return;
        }
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;
    use std::fs;

    fn manifest(language: &str) -> String {
        format!(
            r#""AppState"
{{
    "appid" "42"
    "name" "Game"
    "installdir" "Game"
    "StateFlags" "4"
    "buildid" "17"
    "UserConfig"
    {{
        "language" "german"
    }}
    "MountedConfig"
    {{
        "Language" "{language}"
    }}
}}"#
        )
    }

    #[test]
    fn worker_respects_mounted_language_without_mutating_preferences() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("steamapps");
        let dir = apps.join("common/Game");
        fs::create_dir_all(&dir).unwrap();
        let path = apps.join("appmanifest_42.acf");
        fs::write(&path, manifest(" PoLISH ")).unwrap();
        let mut p = Prefs::default();
        let target = Target::Steam(42);
        assert_eq!(p.depot_preference(&target).resolve(&dir), "polish");
        assert_eq!(p.steam_files(Some(42)).0, "russian");
        assert!(!p.steam_files_custom(42));
        assert_eq!(
            p.depot_preference(&Target::Steam(24)).resolve(&dir),
            "russian"
        );
        assert_eq!(
            p.depot_preference(&target)
                .resolve(&apps.join("common/Other")),
            "russian"
        );
        fs::write(&path, manifest("unknown")).unwrap();
        assert_eq!(p.depot_preference(&target).resolve(&dir), "german");
        p.english_games = true;
        assert_eq!(p.depot_preference(&target).resolve(&dir), "english");
        p.steam_files_default = "russian".into();
        assert_eq!(p.depot_preference(&target).resolve(&dir), "russian");
        p.steam_files_override.insert(42, "ukrainian".into());
        assert_eq!(p.depot_preference(&target).resolve(&dir), "ukrainian");
    }

    #[test]
    fn unverified_or_ambiguous_manifests_do_not_choose_a_depot() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("steamapps");
        let dir = apps.join("common/Game");
        fs::create_dir_all(&dir).unwrap();
        let path = apps.join("appmanifest_42.acf");
        let base = manifest("polish");
        let duplicate = base.replace("\"polish\"", "\"polish\"\n \"language\" \"ukrainian\"");
        for invalid in [
            base.replace("42", "41"),
            base.replace("Game", "Other"),
            base.replace("\"4\"", "\"2\""),
            base.replace("17", "0"),
            base.replace("AppState", "Other"),
            base.replace("german", "bad")
                .replace("polish", "../../unsupported"),
            duplicate.clone(),
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(library::installed_steam_language(&dir, 42).is_none());
        }
        fs::write(&path, duplicate).unwrap();
        assert_eq!(library::installed_build(&dir, 42).as_deref(), Some("17"));
    }

    #[test]
    fn old_preferences_and_unrecognized_language_use_safe_defaults() {
        let mut p: Prefs = serde_json::from_str(r#"{"english_games": true}"#).unwrap();
        assert_eq!(p.steam_files(Some(10)).0, "english");
        p.steam_files_default = "ukrainian".into();
        p.steam_files_override.insert(10, "../../invalid".into());
        p.steam_files_override.insert(20, "koreana".into());
        let p: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(p.steam_files(Some(10)).0, "ukrainian");
        assert_eq!(p.steam_files(Some(20)).0, "koreana");
        assert_eq!(p.steam_files(None).0, "ukrainian");
        assert_eq!(Prefs::default().steam_files(None).0, "russian");
    }

    #[gpui::test]
    fn selection_is_bound_to_the_profile_and_steam_copy(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.demo = true;
            a.rt.loading = false;
            a.games = crate::library::catalog();
            assert!(a.language_scope(0).is_none());
            a.games[0].owned = true;
            a.games[0].steam = 42;
            a.games[0].sources = vec![crate::model::Launch {
                target: Target::Steam(42),
                dir: Default::default(),
                bytes: 0,
            }];
            let scope = a.language_scope(0).unwrap();
            a.popup = D::Languages(scope);
            a.choose_language(scope, Some("polish"));
            assert_eq!(a.rt.prefs.steam_files(Some(42)).0, "polish");
            assert!(a.popup == D::Sources(0));
            a.popup = D::Languages(scope);
            a.rt.profile_key += 1;
            a.choose_language(scope, None);
            a.rt.profile_key -= 1;
            a.games[0].sources[0].target = Target::Steam(43);
            a.choose_language(scope, None);
            assert!(a.rt.prefs.steam_files_custom(42));
            a.games[0].sources[0].target = Target::Steam(42);
            a.choose_language(scope, None);
            assert!(!a.rt.prefs.steam_files_custom(42));
        })
    }

    #[gpui::test]
    fn properties_follow_the_steam_copy_even_when_epic_is_primary(cx: &mut gpui::TestAppContext) {
        use crate::model::{Launch, SteamCopyLanguage};
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.demo = true;
            a.rt.loading = false;
            a.rt.prefs = Prefs::default();
            a.games = crate::library::catalog();
            let g = &mut a.games[0];
            g.owned = true;
            g.steam = 42;
            let dir = std::path::PathBuf::from("steamapps/common/Game");
            g.sources = vec![
                Launch {
                    target: Target::Epic("id".into()),
                    dir: Default::default(),
                    bytes: 0,
                },
                Launch {
                    target: Target::Steam(42),
                    dir: dir.clone(),
                    bytes: 10,
                },
            ];
            g.steam_copy_language = Some(std::sync::Arc::new(SteamCopyLanguage {
                app: 42,
                dir,
                code: "polish",
            }));
            let scope = a.language_scope(0).unwrap();
            assert_eq!(a.scope_language(scope).0, "polish");
            a.popup = D::Languages(scope);
            a.choose_language(scope, Some("french"));
            assert_eq!(a.scope_language(scope).0, "french");
            assert!(a.scope_language_label(scope).contains("Польский"));
            a.popup = D::Languages(scope);
            a.choose_language(scope, None);
            assert_eq!(a.scope_language(scope).0, "polish");
            a.games[0].sources[1].dir = "elsewhere".into();
            assert_eq!(a.scope_language(scope).0, "russian");
            a.games[0].sources.pop();
            assert!(a.language_scope(0).is_none());
        });
    }
}
