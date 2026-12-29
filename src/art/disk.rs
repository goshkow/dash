//! Bounded storage for public artwork. Hashes choose a slot, never identity.
use super::{Arc, ImageCacheError, RenderImage, STATIC_LIMIT};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const WEEK: Duration = Duration::from_secs(7 * 86400);
const BADGE_SLOT: usize = 1024 * 1024;

pub(crate) fn cached_badge(
    key: &str,
    fetch: impl FnOnce() -> Result<Vec<u8>, ImageCacheError>,
    decode: impl Fn(&[u8]) -> Result<Arc<RenderImage>, ImageCacheError>,
) -> Result<Arc<RenderImage>, ImageCacheError> {
    let dir = crate::library::data_path().join("art").join("badges");
    Slots::Badges.get(&dir, key, fetch, decode)
}

#[derive(Clone, Copy)]
pub(super) enum Slots {
    Covers,
    Badges,
}

impl Slots {
    fn file(self, dir: &Path, key: &str) -> PathBuf {
        let slots = match self {
            Self::Covers => 64,
            Self::Badges => 128,
        };
        let mut hash = DefaultHasher::new();
        key.hash(&mut hash);
        dir.join(format!("{:02x}.img", hash.finish() % slots))
    }

    pub(super) fn get<T>(
        self,
        dir: &Path,
        key: &str,
        fetch: impl FnOnce() -> Result<Vec<u8>, ImageCacheError>,
        decode: impl Fn(&[u8]) -> Result<T, ImageCacheError>,
    ) -> Result<T, ImageCacheError> {
        let file = self.file(dir, key);
        // Length-prefix badge URLs so matching a shorter URL cannot consume
        // bytes of a different image in the same slot. Include key in budget.
        let header;
        let (key, limit) = match self {
            Self::Covers => (key.as_bytes(), STATIC_LIMIT + key.len()),
            Self::Badges => {
                header = format!("{}:{key}", key.len());
                (header.as_bytes(), BADGE_SLOT)
            }
        };
        let read = || {
            let input = fs::File::open(&file).ok()?;
            if matches!(self, Self::Badges)
                && input.metadata().ok()?.modified().ok()?.elapsed().ok()? >= WEEK
            {
                return None;
            }
            let mut buf = Vec::new();
            input.take(limit as u64 + 1).read_to_end(&mut buf).ok()?;
            if buf.len() > limit {
                return None;
            }
            decode(buf.strip_prefix(key)?).ok()
        };
        if let Some(image) = read() {
            return Ok(image);
        }
        let data = fetch()?;
        let image = decode(&data)?;
        // A valid but unusually large badge can still be displayed. Publish
        // only after decoding succeeds, atomically alongside the old entry.
        if key.len() + data.len() <= limit && fs::create_dir_all(dir).is_ok() {
            if let Ok(mut tmp) = tempfile::NamedTempFile::new_in(dir) {
                if tmp
                    .write_all(key)
                    .and_then(|_| tmp.write_all(&data))
                    .is_ok()
                {
                    let _ = tmp.persist(file);
                }
            }
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(data: &[u8]) -> Result<u8, ImageCacheError> {
        match data {
            [1, value] => Ok(*value),
            _ => Err(ImageCacheError::Asset("bad badge".into())),
        }
    }

    #[test]
    fn expired_and_corrupt_badges_are_replaced_only_after_successful_decode() {
        let dir = tempfile::tempdir().unwrap();
        let key = "test.png";
        let file = Slots::Badges.file(dir.path(), key);
        let load = |data| Slots::Badges.get(dir.path(), key, || Ok(data), decode);
        assert_eq!(load(vec![1, 7]).unwrap(), 7);
        assert_eq!(load(vec![]).unwrap(), 7);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - WEEK - Duration::from_secs(1))
            .unwrap();
        assert_eq!(load(vec![1, 8]).unwrap(), 8);
        let mut broken = fs::read(&file).unwrap();
        broken.pop();
        fs::write(&file, &broken).unwrap();
        assert!(load(vec![2]).is_err());
        assert_eq!(fs::read(&file).unwrap(), broken);
        assert_eq!(load(vec![1, 9]).unwrap(), 9);
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn badge_slot_collisions_and_large_downloads_cannot_reuse_wrong_data() {
        let dir = tempfile::tempdir().unwrap();
        let key = "test.png";
        let file = Slots::Badges.file(dir.path(), key);
        let other = (0..10000)
            .map(|i| format!("{key}{i}"))
            .find(|other| Slots::Badges.file(dir.path(), other) == file)
            .unwrap();
        let read = |key: &str, data: Vec<u8>| {
            Slots::Badges
                .get(dir.path(), key, || Ok(data), |bytes| Ok(bytes.len()))
                .unwrap()
        };
        assert_eq!(read(&other, vec![2]), 1);
        assert_eq!(read(key, vec![1, 2]), 2);
        assert_eq!(read(&other, vec![1; BADGE_SLOT + 1]), BADGE_SLOT + 1);
        assert_eq!(read(key, vec![]), 2);
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
