//! An Epic installation record supplies component hints, never authorization.
//! A matching receipt lets DASH keep a later choice without changing EGL.
use super::*;
use library::EpicInstall;

pub(super) fn source(app: &str, dir: &Path, install: &EpicInstall) -> Option<String> {
    let EpicInstall::Current { tags, exe, version } = install else {
        return None;
    };
    if version.trim().is_empty() || relative(exe).is_err() {
        return None;
    }
    let identity = serde_json::to_string(&(app, dir.to_str()?, tags, exe, version)).ok()?;
    Some(resume::fingerprint(&identity))
}

impl Packages {
    pub(in crate::install) fn has_external(&self) -> bool {
        self.external.is_some()
    }

    pub(in crate::install) fn detach_after_move(&mut self) {
        // The adopted selection belongs to DASH. The fingerprint, unlike
        // those tags, was only valid for the previous directory.
        self.external = None;
    }

    pub(in crate::install) fn verified_external(
        &self,
        app: &str,
        dir: &Path,
        found: &EpicInstall,
    ) -> bool {
        self.has_external() && self.external == source(app, dir, found)
    }

    pub(super) fn from_installation(
        app: &str,
        dir: &Path,
        previous: Option<&Record>,
        found: EpicInstall,
    ) -> Result<Self> {
        let footprint = source(app, dir, &found);
        let old = previous.filter(|r| {
            !r.removed && r.directory == dir && matches!(&r.target, Target::Epic(key) if key == app)
        });
        // Once DASH verified a file index its component selection belongs to
        // this copy. A changed EGL build can require a new manual verification,
        // never implicitly opt the player in to new optional packages.
        let verified = old.is_some_and(|r| !r.transaction.is_empty() && !r.index.is_empty());
        // Ambiguous remnants must not trigger a reset to all packages. A real
        // removal of EGL alone, however, leaves the verified DASH choice intact.
        if old.is_some_and(|r| r.epic_packages.has_external())
            && (matches!(
                found,
                EpicInstall::Inactive | EpicInstall::Located(_) | EpicInstall::Elsewhere
            ) || (matches!(found, EpicInstall::Current { .. }) && footprint.is_none()))
        {
            return Err(CHANGED);
        }
        let missing_tags = matches!(
            found,
            EpicInstall::Current { tags: None, .. } | EpicInstall::Located(_)
        ) || (matches!(found, EpicInstall::Missing)
            && (old.is_some() || dir.join(".egstore").is_dir()));
        let mut selected =
            Self::resolve(app, dir, old, if verified { None } else { found.tags() })?;
        if missing_tags
            && !verified
            && selection::supports_components(app)
            && selected.requested.is_empty()
            && selected.excluded.is_none()
        {
            selected.recover_dir = Some(dir.to_path_buf());
        }
        selected.external = footprint;
        Ok(selected)
    }
}
