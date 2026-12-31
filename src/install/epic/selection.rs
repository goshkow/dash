//! The picker only exposes known optional groups. BuildPatch InstallTags
//! alone do not tell us which tags a title requires at startup.
use super::*;
use std::collections::BTreeMap;

mod installed;
pub(crate) use installed::installed_components;
pub(super) use installed::Snapshot;

// Stable bit positions in receipts and installed records, never UI indexes.
const HIGH: u32 = 1;
const EPIC: u32 = 2;
const STREAMED: u32 = 4;
const HD: u32 = 8;
const LABELS: &[(&str, &str)] = &[
    ("high_assets", "Высокое качество текстур"),
    ("epic_assets", "Эпическое качество текстур"),
    ("streamed", "Предзагрузка потоковых ресурсов"),
    ("hd_textures", "Текстуры высокого разрешения"),
    ("de", "Немецкий"),
    ("es", "Испанский"),
    ("fr", "Французский"),
    ("it", "Итальянский"),
    ("ja", "Японский"),
    ("ko", "Корейский"),
    ("zh", "Китайский (упрощённый)"),
    ("pl", "Польский"),
    ("pt", "Португальский (Бразилия)"),
    ("ru", "Русский"),
    ("mx", "Испанский (Латинская Америка)"),
    ("cs", "Чешский"),
    ("tr", "Турецкий"),
    ("tw", "Китайский (традиционный)"),
];

// Windows component identifiers cross-checked against the SDL catalog
// (https://api.legendary.gl/v1/sdl/<artifact>.json). Never send the user's
// library there or accept an arbitrary remote exclusion list. English and
// unrecognized groups stay in the base, even after a publisher adds tags.
fn languages(name: &str) -> &'static [&'static str] {
    match name {
        "4fa3d8d9b2cb4714a19a38d1a598be8f"
        | "562d4a2c1b3147b089a7c453e3ddbcbe"
        | "5daeb974a22a435988892319b3a4f476"
        | "7dcfb9cd9d134728b2646466c34c7b3b"
        | "b290229eb58045cbab9501640f3278f3"
        | "c8dae1ab0570475a8b38a9041e614840"
        | "ee9a44b4530942499ef1c8c390731fce" => &["german", "spanish", "french", "italian"],
        "5be88c20a859439baeb1667d06a3aed2" => &[
            "german", "spanish", "french", "italian", "japanese", "korean", "chinese",
        ],
        "adeae8bbfc94427db57c7dfecce3f1d4" => &["German", "Spanish", "French", "Italian"],
        "Ginger" => &[
            "voice_de_de",
            "voice_es_es",
            "voice_fr_fr",
            "voice_it_it",
            "voice_ja_jp",
            "voice_ko_kr",
            "voice_zh_cn",
            "voice_pl_pl",
            "voice_pt_br",
            "voice_ru_ru",
        ],
        "Lavender" => &[
            "loc_ger", "loc_spa", "loc_fre", "loc_ita", "", "", "", "loc_pol", "loc_bra",
            "loc_rus", "loc_mex",
        ],
        "Suphalak" | "a019487eae90442baa6e2cc84a61447e" => &[
            "language_german",
            "language_spanish",
            "language_french",
            "language_italian",
            "",
            "language_korean",
            "language_chinese_simplified",
            "language_polish",
            "language_brazilian",
            "language_russian",
            "",
            "language_czech",
            "language_turkish",
            "language_chinese_traditional",
        ],
        "a1e2ce30defe4a9187ebc14fc9d2bd8b" => &[
            "Deutsch",
            "Spanish",
            "French",
            "Italian",
            "Japanese",
            "",
            "Simplified_Chinese",
            "",
            "Portuguese",
            "Russian",
        ],
        "e3306721e7c64f1cbf71235bcb260d53" => &[
            "loc_german",
            "loc_es",
            "loc_fr",
            "loc_it",
            "loc_ja",
            "",
            "",
            "",
            "loc_pt-BR",
            "",
            "loc_es-419",
        ],
        "fa4240e57a3c46b39f169041b7811293" => &[
            "de-DE", "es-ES", "fr-FR", "it-IT", "ja-JP", "", "", "", "pt-BR", "", "es-MX",
        ],
        _ => &[],
    }
}

pub(super) fn group(name: &str, tag: &str) -> u32 {
    match (name, tag) {
        (_, "") => 0,
        ("Fortnite", "FortniteBROnDemand" | "FortniteBROnDemandOptional") => STREAMED,
        ("Fortnite", "FortniteBREpicOptionalInstall") => EPIC,
        (
            "Fortnite",
            "FortniteBRHighOptionalInstall" | "FortniteBRHighOptionalInstallPlaceholder",
        ) => HIGH,
        ("Fortnite", t) => match t.strip_suffix("Optional") {
            Some(
                "CosmeticPreInstall"
                | "DefaultGameplayChunk"
                | "Encrypted"
                | "FNOne"
                | "FatCosmo"
                | "FortniteBR"
                | "FortniteCatchAll"
                | "FrontEnd"
                | "GFP_BRCosmetics"
                | "GFP_BRRoot"
                | "GFP_BaseInstallRoot"
                | "GFP_BlitzRoot"
                | "GFP_CreativeRoot"
                | "GFP_JunoRoot"
                | "GFP_SaveTheWorldRoot"
                | "GFP_Sparks"
                | "Langde"
                | "Langes419"
                | "LangesES"
                | "Langfr"
                | "Langit"
                | "Langpl"
                | "Langru"
                | "LangzhCN"
                | "Startup",
            ) => HIGH,
            _ => 0,
        },
        ("575efd0b5dd54429b035ffc8fe2d36d0", "hd_textures") => HD,
        _ => languages(name)
            .iter()
            .position(|&s| s == tag)
            .map_or(0, |i| 1 << (i + 4)),
    }
}

fn groups(app: &str) -> u32 {
    let name = app.rsplit(':').next().unwrap_or_default();
    match name {
        "Fortnite" => HIGH | EPIC | STREAMED,
        "575efd0b5dd54429b035ffc8fe2d36d0" => HD,
        _ => languages(name)
            .iter()
            .fold(0, |mask, t| mask | group(name, t)),
    }
}

pub(super) fn allowed(app: &str, excluded: u32) -> bool {
    excluded & !groups(app) == 0
}

pub(crate) fn supports_components(app: &str) -> bool {
    groups(app) != 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Baseline {
    transaction: String,
    index: String,
    excluded: u32,
    bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    imported: Option<Imported>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external: Option<String>,
}

// Keep the receipt bounded even if the EGL selection contains thousands of tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Imported {
    build: String,
    selection: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Choice {
    app: String,
    location: String,
    hash: String,
    excluded: u32,
    bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<Baseline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    required: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staged: Option<u64>,
}

impl Choice {
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn is_change(&self) -> bool {
        self.before.is_some()
    }

    pub(crate) fn required(&self) -> u64 {
        self.required.unwrap_or(self.bytes)
    }

    pub(crate) fn matches_before(&self, before: &str) -> bool {
        self.before
            .as_ref()
            .is_none_or(|old| old.transaction == before)
    }

    pub(super) fn check_source(&self, app: &str, dir: &Path) -> Result<Packages> {
        if !self.suitable(app, dir) {
            return Err(CHANGED);
        }
        if let Some(before) = &self.before {
            before.checked_packages(app, dir)
        } else {
            Packages::current(app, dir)?
                .is_empty()
                .then(Packages::default)
                .ok_or(CHANGED)
        }
    }

    pub(crate) fn suitable(&self, app: &str, dir: &Path) -> bool {
        self.app == app
            && dir
                .to_str()
                .is_some_and(|path| self.location == resume::fingerprint(path))
            && self.bytes > 0
            && self.hash.len() == 40
            && self.hash.bytes().all(|c| c.is_ascii_hexdigit())
            && allowed(app, self.excluded)
            && match (&self.before, self.required) {
                (Some(old), Some(required)) => {
                    old.valid(app)
                        && old.excluded != self.excluded
                        && self
                            .bytes
                            .checked_sub(required)
                            .and_then(|saved| saved.checked_sub(self.staged.unwrap_or_default()))
                            .is_some_and(|reused| reused <= old.bytes)
                }
                (None, None) => self.staged.is_none(),
                _ => false,
            }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Components {
    choice: Choice,
    available: u32,
    tags: Vec<String>,
    // Files with identical alternatives share one bucket. Repeated tags do
    // not double count, and rendering never walks a full installation.
    sizes: BTreeMap<u32, u64>,
    // Estimated space saved by reusing indexed content, by the same grouping.
    // Actual file contents are always checked independently by Payload.
    reusable: BTreeMap<u32, u64>,
    // Partially written output files are overwritten in place. Their
    // lengths reduce space requirements, never the verification workload.
    staged: BTreeMap<u32, u64>,
    network: Option<BTreeMap<u32, Option<u64>>>,
}

// An encoded chunk may serve files from several optional packs. Collapse
// its membership once so toggling packs never rescans a large manifest.
fn network_groups(
    m: &DownloadManifest,
    masks: &[u32],
    retained: &[bool],
) -> BTreeMap<u32, Option<u64>> {
    let mut ids = std::collections::HashMap::<&str, u32>::new();
    for ((file, &mask), &present) in m.file_manifest_list.iter().zip(masks).zip(retained) {
        if present {
            continue;
        }
        for part in &file.file_chunk_parts {
            ids.entry(part.guid.as_str())
                .and_modify(|group| {
                    *group = if *group == 0 || mask == 0 {
                        0
                    } else {
                        *group | mask
                    }
                })
                .or_insert(mask);
        }
    }
    let mut sizes = BTreeMap::new();
    for (id, mask) in ids {
        let sum = sizes.entry(mask).or_insert(Some(0u64));
        *sum = sum.and_then(|n| n.checked_add(delivery::encoded_size(m, id)?));
    }
    sizes
}

impl Components {
    pub(crate) fn uses_epic_record(&self) -> bool {
        self.choice
            .before
            .as_ref()
            .is_some_and(|b| b.external.is_some())
    }

    fn new(app: &str, dir: &Path, hash: &str, sizes: BTreeMap<u32, u64>) -> Self {
        let available = sizes.keys().fold(0, |acc, &m| acc | m);
        let tags = LABELS
            .iter()
            .enumerate()
            .filter(|(i, _)| available & (1 << i) != 0)
            .map(|(_, (name, _))| name.to_string())
            .collect();
        let choice = Choice {
            app: app.into(),
            location: resume::fingerprint(&dir.to_string_lossy()),
            hash: hash.into(),
            excluded: 0,
            bytes: 0,
            before: None,
            required: None,
            staged: None,
        };
        Self {
            choice,
            available,
            tags,
            sizes,
            reusable: Default::default(),
            staged: Default::default(),
            network: None,
        }
    }

    fn index(&self, i: usize) -> Option<usize> {
        let key = self.tags.get(i)?;
        LABELS.iter().position(|(tag, _)| *tag == key)
    }
    pub(crate) fn tags(&self) -> &[String] {
        &self.tags
    }
    pub(crate) fn label(&self, i: usize) -> &str {
        self.index(i).map_or("", |n| LABELS[n].1)
    }
    pub(crate) fn enabled(&self, i: usize) -> bool {
        self.index(i)
            .is_some_and(|n| self.choice.excluded & (1 << n) == 0)
    }
    fn toggled(&self, i: usize) -> Option<u32> {
        let bit = 1 << self.index(i)?;
        let mut excluded = self.choice.excluded ^ bit;
        if bit == HIGH && excluded & HIGH != 0 {
            excluded |= self.available & EPIC;
        } else if bit == EPIC && excluded & EPIC == 0 {
            excluded &= !HIGH;
        }
        Some(excluded)
    }
    pub(crate) fn toggle(&mut self, i: usize) -> bool {
        let Some(next) = self.toggled(i) else {
            return false;
        };
        self.choice.excluded = next;
        true
    }
    pub(crate) fn all(&mut self, selected: bool) {
        self.choice.excluded = if selected { 0 } else { self.available };
    }
    pub(crate) fn base(&self) -> u64 {
        self.sizes.get(&0).copied().unwrap_or_default()
    }
    pub(crate) fn full(&self) -> u64 {
        self.sizes.values().sum()
    }
    fn size(&self, excluded: u32) -> u64 {
        Self::included(&self.sizes, excluded)
    }
    fn included(sizes: &BTreeMap<u32, u64>, excluded: u32) -> u64 {
        sizes
            .iter()
            .filter(|&(&m, _)| m == 0 || m & !excluded != 0)
            .map(|(_, size)| size)
            .sum()
    }
    pub(crate) fn bytes(&self) -> u64 {
        self.size(self.choice.excluded)
    }
    pub(crate) fn required(&self) -> u64 {
        self.bytes()
            .saturating_sub(Self::included(&self.reusable, self.choice.excluded))
            .saturating_sub(Self::included(&self.staged, self.choice.excluded))
    }
    // The verified delivery plan supersedes this estimate, particularly
    // when existing bytes can supply fragments across different files.
    pub(crate) fn download_bytes(&self) -> Option<u64> {
        let excluded = self.choice.excluded;
        if Self::included(&self.staged, excluded) > 0 {
            return None;
        }
        self.network
            .as_ref()?
            .iter()
            .filter(|&(&m, _)| m == 0 || m & !excluded != 0)
            .try_fold(0u64, |sum, (_, bytes)| sum.checked_add((*bytes)?))
    }
    pub(crate) fn installed_bytes(&self) -> Option<u64> {
        self.choice.before.as_ref().map(|old| old.bytes)
    }
    pub(crate) fn changed(&self) -> bool {
        self.choice
            .before
            .as_ref()
            .is_none_or(|old| self.choice.excluded != old.initial(self.available))
    }
    pub(crate) fn delta(&self, i: usize) -> u64 {
        self.toggled(i)
            .map_or(0, |next| self.bytes().abs_diff(self.size(next)))
    }
    pub(crate) fn linked(&self, i: usize) -> Option<&str> {
        let changed = self.choice.excluded ^ self.toggled(i)?;
        let others = changed & !(1 << self.index(i)?);
        LABELS.get(others.trailing_zeros() as usize).map(|p| p.1)
    }
    pub(crate) fn error(&self) -> Option<&'static str> {
        if !self.changed() {
            return Some("Выберите компоненты, которые нужно добавить или убрать");
        }
        (self.base() == 0).then_some("Не найдены обязательные файлы игры")
    }
    pub(crate) fn valid(&self) -> bool {
        self.error().is_none()
    }
    pub(crate) fn choice(&self) -> Result<Choice> {
        if let Some(error) = self.error() {
            return Err(error);
        }
        let staged = Self::included(&self.staged, self.choice.excluded);
        Ok(Choice {
            bytes: self.bytes(),
            required: self.choice.is_change().then(|| self.required()),
            staged: (staged > 0).then_some(staged),
            ..self.choice.clone()
        })
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview(app: &str, dir: &Path) -> Self {
        // Example file sizes from the verified Fortnite manifest. These
        // values are only used by the screenshot and test fixtures.
        let mut sample = Self::new(
            app,
            dir,
            &"1".repeat(40),
            [
                (0, 47_186_990_270),
                (HIGH, 7_315_781_008),
                (EPIC, 31_174_520_412),
                (STREAMED, 83_572_478_243),
            ]
            .into_iter()
            .collect(),
        );
        sample.network = Some(
            [
                (0, Some(43_274_970_435)),
                (HIGH, Some(7_271_483_293)),
                (EPIC, Some(30_218_125_396)),
                (STREAMED, Some(81_542_760_783)),
            ]
            .into(),
        );
        sample
    }

    #[cfg(test)]
    pub(crate) fn tiny(app: &str, dir: &Path) -> Self {
        let mut sample = Self::preview(app, dir);
        sample.network = None;
        for size in sample.sizes.values_mut() {
            *size >>= 20;
        }
        sample
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview_installed(app: &str, dir: &Path) -> Self {
        Self::preview(app, dir).as_installed_sample()
    }

    #[cfg(test)]
    pub(crate) fn tiny_installed(app: &str, dir: &Path) -> Self {
        Self::tiny(app, dir).as_installed_sample()
    }

    #[cfg(any(test, feature = "previews"))]
    fn as_installed_sample(mut self) -> Self {
        self.all(false);
        self.reusable.insert(0, self.base());
        if let Some(network) = &mut self.network {
            network.remove(&0);
            network.insert(HIGH, Some(7_289_139_678));
        }
        self.choice.before = Some(Baseline {
            transaction: "f-12".into(),
            index: "a".repeat(64),
            excluded: self.available,
            bytes: self.base(),
            imported: None,
            external: (std::env::var("DASH_PREVIEW_EPIC_RECORD").as_deref() == Ok("1"))
                .then(|| "b".repeat(64)),
        });
        self
    }
}

pub(crate) async fn components(mut api: EpicGames, app: &str, dir: &Path) -> Result<Components> {
    game_manifest(&mut api, app, Mode::Inspect(app, dir))
        .await?
        .components
        .ok_or(CHANGED)
}

#[derive(Clone, Copy)]
pub(super) enum Mode<'a> {
    Existing(&'a Packages),
    Inspect(&'a str, &'a Path),
    Installed(&'a str, &'a Path, &'a Snapshot),
    Confirmed(&'a Choice),
    Imported(&'a Choice, &'a Packages),
}

impl Mode<'_> {
    pub(super) fn check_hash(self, hash: &str) -> Result<()> {
        if let Self::Confirmed(c) | Self::Imported(c, _) = self {
            if !c.hash.eq_ignore_ascii_case(hash) {
                return Err(CHANGED);
            }
        }
        Ok(())
    }

    pub(super) fn read(
        self,
        data: &[u8],
        name: &str,
        hash: &str,
    ) -> Result<Option<(DownloadManifest, Packages, Option<Components>)>> {
        if let Self::Existing(p) = self {
            if p.excluded.is_none() && p.recover_dir.is_none() {
                return Ok(manifest::plan(data, p)?.map(|(m, mut selected)| {
                    selected.external.clone_from(&p.external);
                    (m, selected, None)
                }));
            }
        }
        self.check_hash(hash)?;
        let original = match self {
            Self::Installed(_, _, s) if !s.packages.requested.is_empty() => Some(&s.packages),
            Self::Imported(_, saved) => Some(saved),
            _ => None,
        };
        let catalogue = if let Some(saved) = original {
            manifest::imported_catalogue(data, name, saved)
        } else {
            manifest::catalogue(data, name).map(|(m, masks)| (m, masks, BTreeSet::new()))
        };
        let Some((mut m, mut masks, options)) = catalogue else {
            return Ok(None);
        };
        let path = relative(&m.launch_exe_string)?;
        let Some(index) = m.file_manifest_list.iter().position(|file| {
            relative(&file.filename)
                .is_ok_and(|f| f.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
        }) else {
            return Err(NO_ENTRY);
        };
        // Never allow an optional group to remove the published executable.
        let protected = masks[index];
        if protected != 0 {
            for mask in &mut masks {
                if *mask & protected != 0 {
                    *mask = 0;
                }
            }
        }
        let excluded = match self {
            Self::Inspect(app, dir) | Self::Installed(app, dir, _) => {
                let mut sizes = BTreeMap::<u32, u64>::new();
                for (&mask, file) in masks.iter().zip(&m.file_manifest_list) {
                    let bytes = u64::try_from(file.size()).map_err(|_| PATH_ERROR)?;
                    let size = sizes.entry(mask).or_default();
                    *size = size.checked_add(bytes).ok_or(PATH_ERROR)?;
                }
                let mut c = Components::new(app, dir, hash, sizes);
                if let Some(e) = c.error() {
                    return Err(e);
                }
                if c.full() != checked_size(&m, || Ok(()))? {
                    return Err(CHANGED);
                }
                let mut retained = vec![false; masks.len()];
                if let Self::Installed(_, _, snapshot) = self {
                    snapshot.select(dir, &mut c, &m, &masks, &mut retained)?;
                }
                c.network = Some(network_groups(&m, &masks, &retained));
                return Ok(Some((m, Packages::default(), Some(c))));
            }
            Self::Existing(p) => match &p.recover_dir {
                Some(dir) => installed::recover_groups(dir, &m, &masks)?,
                None => p.excluded.unwrap_or_default(),
            },
            Self::Confirmed(c) | Self::Imported(c, _) => c.excluded,
        };
        let available = masks.iter().fold(0, |acc, &m| acc | m);
        if excluded & !available != 0
            || (excluded & HIGH != 0 && available & EPIC != 0 && excluded & EPIC == 0)
        {
            return Err(CHANGED);
        }
        let mut masks = masks.into_iter();
        m.file_manifest_list.retain(|_| {
            masks
                .next()
                .is_some_and(|mask| mask == 0 || mask & !excluded != 0)
        });
        if let Self::Confirmed(c) | Self::Imported(c, _) = self {
            if c.before
                .as_ref()
                .is_some_and(|old| old.initial(available) == excluded)
            {
                return Err(CHANGED);
            }
            if m.file_manifest_list
                .iter()
                .map(|file| file.size())
                .sum::<u128>()
                != u128::from(c.bytes)
            {
                return Err(CHANGED);
            }
        }
        if let Self::Imported(c, old) = self {
            // Preserve all unexposed options. Apply the user's edit to the
            // real tag list and prove it selects the exact previewed files.
            let mut requested = old.requested.clone();
            requested.retain(|tag| group(name, tag) == 0);
            requested.extend(
                options
                    .into_iter()
                    .filter(|tag| group(name, tag) & excluded == 0),
            );
            requested.insert(String::new());
            if requested.len() > 4096 {
                return Err(CHANGED);
            }
            let updated = Packages {
                requested,
                ..Default::default()
            };
            let Some((applied, mut selected)) = manifest::plan(data, &updated)? else {
                return Err(CHANGED);
            };
            if !m
                .file_manifest_list
                .iter()
                .map(|f| &f.filename)
                .eq(applied.file_manifest_list.iter().map(|f| &f.filename))
            {
                return Err(CHANGED);
            }
            selected.before.clone_from(&c.before);
            selected.external = c.before.as_ref().and_then(|b| b.external.clone());
            return Ok(Some((applied, selected, None)));
        }
        let selected = Packages {
            recover_dir: match self {
                Self::Existing(p) => p.recover_dir.clone(),
                _ => None,
            },
            external: match self {
                Self::Existing(p) => p.external.clone(),
                Self::Confirmed(c) => c.before.as_ref().and_then(|b| b.external.clone()),
                _ => None,
            },
            excluded: (excluded != 0).then_some(excluded),
            fresh: matches!(self, Self::Confirmed(c) if !c.is_change()),
            before: if let Self::Confirmed(c) = self {
                c.before.clone()
            } else {
                None
            },
            ..Default::default()
        };
        Ok(Some((m, selected, None)))
    }
}
