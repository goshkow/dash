//! Bounded BuildPatch fields shared by game manifests and cloud saves.
use flate2::{Decompress, FlushDecompress, Status};
use sha1::{Digest, Sha1};
use std::borrow::Cow;

pub(crate) type Guid = [u32; 4];

/// Keep the limits and supported versions of saves separate from game packages.
/// Only plain and zlib payloads are supported. Any other storage flags fail closed.
pub(crate) fn payload(data: &[u8], max: usize, latest: u32) -> Option<Cow<'_, [u8]>> {
    let mut header = Reader(data);
    if header.word()? != 0x44be_c00c {
        return None;
    }
    let size = header.word()? as usize;
    let raw = header.count(max)?;
    let packed = header.count(max)?;
    let hash = header.hash()?;
    let flags = header.byte()?;
    let version = header.word()?;
    if !(12..=latest).contains(&version) || raw == 0 || size != if version >= 22 { 73 } else { 41 }
    {
        return None;
    }
    let bytes = data.get(size..)?;
    if packed != bytes.len() {
        return None;
    }
    let body = match flags {
        0 if raw == packed => Cow::Borrowed(bytes),
        1 => {
            let mut decoded = vec![0; raw + 1];
            let mut z = Decompress::new(true);
            if z.decompress(bytes, &mut decoded, FlushDecompress::Finish)
                .ok()?
                != Status::StreamEnd
                || z.total_in() != packed as u64
                || z.total_out() != raw as u64
            {
                return None;
            }
            decoded.truncate(raw);
            Cow::Owned(decoded)
        }
        _ => return None,
    };
    (Sha1::digest(body.as_ref())[..] == hash).then_some(body)
}

// Each section is its own bounded reader. A short field cannot consume the
// next section even when the manifest's outer checksum is correct.
pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl<'a> Reader<'a> {
    pub(crate) fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub(crate) fn byte(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }

    pub(crate) fn word(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.array()?))
    }

    pub(crate) fn count(&mut self, limit: usize) -> Option<usize> {
        let n = self.word()? as usize;
        (n <= limit).then_some(n)
    }

    pub(crate) fn guid(&mut self) -> Option<Guid> {
        let id = [self.word()?, self.word()?, self.word()?, self.word()?];
        (id != [0; 4]).then_some(id)
    }

    pub(crate) fn hash(&mut self) -> Option<[u8; 20]> {
        let hash = self.array()?;
        (hash != [0; 20]).then_some(hash)
    }

    // Unreal FString lengths include the terminator. Negative lengths count
    // UTF-16 code units rather than bytes.
    pub(crate) fn string(&mut self) -> Option<String> {
        let len = i32::from_le_bytes(self.array()?);
        let value = match len {
            0 => String::new(),
            1..=4096 => std::str::from_utf8(self.take(len as usize)?.strip_suffix(&[0])?)
                .ok()?
                .to_owned(),
            -4096..=-1 => {
                let bytes = self.take((-len as usize) * 2)?.strip_suffix(&[0, 0])?;
                char::decode_utf16(
                    bytes
                        .chunks_exact(2)
                        .map(|p| u16::from_le_bytes([p[0], p[1]])),
                )
                .collect::<Result<String, _>>()
                .ok()?
            }
            _ => return None,
        };
        (!value.contains('\0')).then_some(value)
    }

    pub(crate) fn strings(&mut self, n: usize) -> Option<()> {
        for _ in 0..n {
            self.string()?;
        }
        Some(())
    }

    pub(crate) fn section(&mut self, max_version: u8) -> Option<(u8, Self)> {
        let size = (self.word()? as usize).checked_sub(4)?;
        let mut section = Self(self.take(size)?);
        let version = section.byte()?;
        (version <= max_version).then_some((version, section))
    }

    pub(crate) fn finish(self) -> Option<()> {
        self.0.is_empty().then_some(())
    }
}
