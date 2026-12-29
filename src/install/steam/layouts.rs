//! Optional boundaries from the last successful install. No host paths,
//! credentials or file data. Stale or unavailable hints never authorize reuse.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const LIMIT: usize = 4 << 20;
const HEADER: usize = 32;

#[derive(Default)]
pub(super) struct Layouts {
    lengths: HashMap<String, Vec<u32>>,
    estimated: usize,
}

fn path(id: u32) -> PathBuf {
    registry().join(format!("steam-{id}.chunks"))
}

impl Layouts {
    pub(super) fn load(id: u32) -> Self {
        Self::read(&path(id)).unwrap_or_default()
    }

    fn read(path: &Path) -> Option<Self> {
        let parent = path.parent()?;
        storage::check_root(parent).ok()?;
        let file = partial_file(path, false).ok()??;
        if file.metadata().ok()?.len() > LIMIT as u64 {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(LIMIT as u64 + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() > LIMIT || bytes.len() <= HEADER {
            return None;
        }
        let (digest, json) = bytes.split_at(HEADER);
        if digest != &Sha256::digest(json)[..] {
            return None;
        }
        Some(Self {
            lengths: serde_json::from_slice(json).ok()?,
            estimated: json.len(),
        })
    }

    pub(super) fn get(&self, stamp: Option<&(u64, String)>) -> Option<&[u32]> {
        let (size, hash) = stamp?;
        let lengths = self.lengths.get(hash)?;
        let sum = lengths.iter().try_fold(0u64, |sum, &len| {
            (len > 0).then_some(())?;
            sum.checked_add(u64::from(len))
        })?;
        (sum == *size).then_some(lengths.as_slice())
    }

    pub(super) fn record(&mut self, hash: &str, lengths: impl ExactSizeIterator<Item = u32>) {
        // A single extent already has a known offset. Budget for commas,
        // key quotes and the maximum decimal representation of each u32.
        let cost = lengths.len().saturating_mul(11).saturating_add(48);
        if lengths.len() < 2
            || hash.len() != 40
            || self.estimated.saturating_add(cost) > LIMIT - HEADER - 2
            || self.lengths.contains_key(hash)
        {
            return;
        }
        self.estimated += cost;
        self.lengths.insert(hash.to_owned(), lengths.collect());
    }

    pub(super) fn save(&self, id: u32) {
        let _ = self.write(&path(id));
    }

    fn write(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_vec(&self.lengths).map_err(|_| PATH_ERROR)?;
        if json.len() > LIMIT - HEADER {
            return Err(PATH_ERROR);
        }
        let mut bytes = Sha256::digest(&json).to_vec();
        bytes.extend(json);
        transaction::write(path, &bytes, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_layouts_are_bounded_replaceable_and_only_match_the_previous_index() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("steam-252490.chunks");
        let stamp = (12, "e".repeat(40));
        let mut hints = Layouts::default();
        hints.record(&stamp.1, [2, 4, 6].into_iter());
        hints.record(&"f".repeat(40), std::iter::repeat_n(1, LIMIT));
        hints.write(&path).unwrap();
        let loaded = Layouts::read(&path).unwrap();
        assert_eq!(loaded.lengths.len(), 1);
        assert_eq!(loaded.get(Some(&stamp)), Some([2, 4, 6].as_slice()));
        assert_eq!(loaded.get(Some(&(9, stamp.1.clone()))), None);
        assert_eq!(loaded.get(Some(&(12, "a".repeat(40)))), None);
        let mut corrupt = fs::read(&path).unwrap();
        corrupt[0] ^= 1;
        fs::write(&path, corrupt).unwrap();
        assert!(Layouts::read(&path).is_none());
        fs::File::create(&path)
            .unwrap()
            .set_len(LIMIT as u64 + 1)
            .unwrap();
        assert!(Layouts::read(&path).is_none());
        Layouts::default().write(&path).unwrap();
        assert!(Layouts::read(&path).unwrap().lengths.is_empty());
    }
}
