//! A single short handoff from the component picker to the download.
//! Never reuse an asset response, a signed CDN link or an account session.
use super::{resume, Duration, Element, Instant};
use std::sync::Mutex;

const LIMIT: usize = 16 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(90);

struct Slot {
    key: String,
    at: Instant,
    bytes: Box<[u8]>,
}

static SLOT: Mutex<Option<Slot>> = Mutex::new(None);

pub(super) fn key(owner: Option<&str>, app: &str, asset: &Element) -> Option<String> {
    let owner = owner.filter(|s| !s.is_empty() && !s.chars().any(char::is_control))?;
    if asset.build_version.trim().is_empty()
        || asset.hash.len() != 40
        || !asset.hash.bytes().all(|c| c.is_ascii_hexdigit())
        || app.rsplit(':').next()? != asset.app_name
    {
        return None;
    }
    Some(resume::fingerprint(&format!(
        "{owner}\0{app}\0{}\0{}",
        asset.hash.to_ascii_lowercase(),
        asset.build_version
    )))
}

fn consume(slot: &mut Option<Slot>, key: &str) -> Option<Vec<u8>> {
    if slot.as_ref()?.at.elapsed() >= TTL {
        *slot = None;
        return None;
    }
    if slot.as_ref()?.key != key {
        return None;
    }
    Some(slot.take()?.bytes.into_vec())
}

pub(super) fn take(key: &str) -> Option<Vec<u8>> {
    consume(&mut *SLOT.lock().ok()?, key)
}

pub(super) fn store(key: String, bytes: Vec<u8>) {
    if bytes.len() > LIMIT {
        return;
    }
    let Some(service) = crate::accounts::service() else {
        return;
    };
    let Ok(mut slot) = SLOT.lock() else { return };
    *slot = Some(Slot {
        key,
        at: Instant::now(),
        bytes: bytes.into_boxed_slice(),
    });
    // The global account runtime outlives the modal, including cancellation.
    // A previous expiry callback cannot remove a newer preparation.
    service.spawn(async {
        tokio::time::sleep(TTL).await;
        if let Ok(mut slot) = SLOT.lock() {
            if slot.as_ref().is_some_and(|s| s.at.elapsed() >= TTL) {
                *slot = None;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_data_is_one_shot_scoped_to_owner_artifact_build_and_digest() {
        let mut asset = Element {
            app_name: "Game".into(),
            build_version: "v1".into(),
            hash: "A".repeat(40),
            ..Default::default()
        };
        let app = "ns:item:Game";
        assert!(key(None, app, &asset).is_none());
        assert!(key(Some("player"), "ns:item:Other", &asset).is_none());
        let original = key(Some("player"), app, &asset).unwrap();
        let mut slot = Some(Slot {
            key: original.clone(),
            at: Instant::now(),
            bytes: Box::new([1]),
        });
        for (owner, target) in [("other", app), ("player", "ns:other:Game")] {
            assert!(consume(&mut slot, &key(Some(owner), target, &asset).unwrap()).is_none());
        }
        asset.build_version = "v2".into();
        assert!(consume(&mut slot, &key(Some("player"), app, &asset).unwrap()).is_none());
        asset.build_version = "v1".into();
        asset.hash = "b".repeat(40);
        assert!(consume(&mut slot, &key(Some("player"), app, &asset).unwrap()).is_none());
        assert_eq!(consume(&mut slot, &original), Some(vec![1]));
        assert!(consume(&mut slot, &original).is_none());
        let mut stale = Some(Slot {
            key: original.clone(),
            at: Instant::now() - TTL,
            bytes: Box::new([1]),
        });
        assert!(consume(&mut stale, &original).is_none());
        assert!(stale.is_none());
    }
}
