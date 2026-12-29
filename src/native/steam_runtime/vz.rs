//! Valve VZip version 'a' wraps raw LZMA1. See SteamKit2/Util/VZipUtil.cs.
use super::{
    crc32_update, hex_lower, read_u32_le, Package, DISK_FAILED, EXTRACT_FAILED, MAX_PACKAGE_BYTES,
    VERIFY_FAILED,
};
use lzma_rust2::{lzma_get_memory_usage_by_props, LzmaReader};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
};

const HEADER: usize = 12; // VZa, timestamp or CRC, five LZMA properties
const FOOTER: usize = 10; // output CRC32, output size, zv
const MAX_DECODER_KIB: u32 = 72 * 1024; // 64 MiB dictionary plus model
const MAX_ZIP_BYTES: u64 = 768 * 1024 * 1024;

/// The transport entry names the VZip itself. Its contained ZIP may use a
/// different compression method than the separately published plain ZIP.
pub(super) fn expand(
    package: &Package,
    encoded: &mut File,
    output: &mut File,
) -> Result<(), &'static str> {
    if !package.file.contains(".zip.vz.")
        || !((HEADER + FOOTER + 5) as u64..=MAX_PACKAGE_BYTES).contains(&package.size)
        || encoded.metadata().map_err(|_| DISK_FAILED)?.len() != package.size
    {
        return Err(VERIFY_FAILED);
    }
    encoded.rewind().map_err(|_| DISK_FAILED)?;
    let mut input = BufReader::with_capacity(256 * 1024, encoded);
    // Verify every byte against sha2vz, including the frame and end marker,
    // before allocating a dictionary or writing any decompressed data.
    let mut hash = Sha256::new();
    let mut size = 0u64;
    loop {
        let bytes = input.fill_buf().map_err(|_| DISK_FAILED)?;
        let n = bytes.len();
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > package.size {
            return Err(VERIFY_FAILED);
        }
        hash.update(bytes);
        input.consume(n);
    }
    if size != package.size || hex_lower(&hash.finalize()) != package.sha256 {
        return Err(VERIFY_FAILED);
    }
    let mut footer = [0; FOOTER];
    input
        .seek(SeekFrom::End(-(FOOTER as i64)))
        .and_then(|_| input.read_exact(&mut footer))
        .map_err(|_| DISK_FAILED)?;
    let mut header = [0; HEADER];
    input
        .rewind()
        .and_then(|_| input.read_exact(&mut header))
        .map_err(|_| DISK_FAILED)?;
    let zip_size = u64::from(read_u32_le(&footer, 4)?);
    if &header[..3] != b"VZa" || &footer[8..] != b"zv" || !(1..=MAX_ZIP_BYTES).contains(&zip_size) {
        return Err(VERIFY_FAILED);
    }
    let expected_crc = read_u32_le(&footer, 0)?;
    let props = header[7];
    let dict = read_u32_le(&header, 8)?;
    let memory = lzma_get_memory_usage_by_props(dict, props).map_err(|_| EXTRACT_FAILED)?;
    if memory > MAX_DECODER_KIB {
        return Err(EXTRACT_FAILED);
    }

    // Keep the footer out of the range decoder, even on a truncated stream.
    let body = input.take(size - (HEADER + FOOTER) as u64);
    let mut decoder = LzmaReader::new_with_props(body, zip_size, props, dict, None)
        .map_err(|_| EXTRACT_FAILED)?;
    // Strict completion in lzma-rust2 accepts both a canonical final range
    // and an explicit LZMA1 end marker after the known number of bytes.
    decoder.set_relaxed_end_condition(false);
    output
        .set_len(0)
        .and_then(|_| output.rewind())
        .map_err(|_| DISK_FAILED)?;
    let result = write_zip(zip_size, decoder, expected_crc, output);
    if result.is_err() {
        output.set_len(0).map_err(|_| DISK_FAILED)?;
    }
    output.rewind().map_err(|_| DISK_FAILED)?;
    result
}

fn write_zip(
    zip_size: u64,
    mut decoder: LzmaReader<std::io::Take<impl Read>>,
    expected_crc: u32,
    output: &mut File,
) -> Result<(), &'static str> {
    let mut crc = u32::MAX;
    let mut written = 0u64;
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let n = decoder.read(&mut buffer).map_err(|_| EXTRACT_FAILED)?;
        if n == 0 {
            break;
        }
        written += n as u64;
        if written > zip_size {
            return Err(VERIFY_FAILED);
        }
        let bytes = &buffer[..n];
        crc = crc32_update(crc, bytes);
        output.write_all(bytes).map_err(|_| DISK_FAILED)?;
    }
    let (body, unused) = decoder.into_parts();
    if written != zip_size || body.limit() != 0 || !unused.is_empty() || !crc != expected_crc {
        return Err(VERIFY_FAILED);
    }
    output.flush().map_err(|_| DISK_FAILED)
}

#[cfg(test)]
mod tests {
    use super::super::{wire, MANIFEST};
    use super::*;

    #[test]
    fn vzip_checks_both_sizes_crc_hash_and_decoder_limits() {
        // An empty ZIP encoded as literal-only LZMA1 (lc=3, lp=0, pb=2),
        // with a timestamp. Test both valid ways to terminate the stream.
        let mut zip = [0; 22];
        zip[..4].copy_from_slice(b"PK\x05\x06");
        let package = |bytes: &[u8]| Package {
            name: "steam_win64".into(),
            file: format!("steam.zip.vz.{}_{}", "1".repeat(40), bytes.len()),
            size: bytes.len() as u64,
            sha256: hex_lower(&Sha256::digest(bytes)),
        };
        let mut frame = b"VZa\x01\x02\x03\x04\x5d\x00\x00\x80\x00".to_vec();
        frame.extend_from_slice(b"\x00\x28\x12\xbc\xa0\x37\xd0");
        frame.resize(HEADER + 24, 0);
        frame.extend_from_slice(&(!crc32_update(u32::MAX, &zip)).to_le_bytes());
        frame.extend_from_slice(&22u32.to_le_bytes());
        frame.extend_from_slice(b"zv");
        let mut output = tempfile::tempfile().unwrap();
        let decode = |pkg: &Package, bytes: &[u8], output: &mut File| {
            let mut input = tempfile::tempfile().unwrap();
            input.write_all(bytes).unwrap();
            expand(pkg, &mut input, output)
        };
        let end = frame.len();
        let mut eos = frame[..HEADER + 20].to_vec();
        eos.extend_from_slice(b"\x48\x91\x0c\x03\xff\xe5\x9a\x00\x00");
        eos.extend_from_slice(&frame[end - FOOTER..]);
        for bytes in [&frame, &eos] {
            output.write_all(&[1; 64]).unwrap();
            decode(&package(bytes), bytes, &mut output).unwrap();
            let mut written = Vec::new();
            output.read_to_end(&mut written).unwrap();
            assert_eq!(written, zip);
        }
        let good = package(&frame);
        let mut wrong = good.clone();
        wrong.size -= 1;
        assert_eq!(decode(&wrong, &frame, &mut output), Err(VERIFY_FAILED));
        // The timestamp does not affect the decoded ZIP or CRC, only sha2vz.
        let mut tampered = frame.clone();
        tampered[3] ^= 1;
        assert_eq!(decode(&good, &tampered, &mut output), Err(VERIFY_FAILED));
        for offset in [2, 11, end - FOOTER, end - 6, end - 1] {
            let mut damaged = frame.clone();
            damaged[offset] ^= 0x80;
            assert!(decode(&package(&damaged), &damaged, &mut output).is_err());
        }
        let short = &frame[..HEADER];
        assert!(decode(&package(short), short, &mut output).is_err());
        frame[end - 6..end - 2].copy_from_slice(&(MAX_ZIP_BYTES as u32 + 1).to_le_bytes());
        assert_eq!(
            decode(&package(&frame), &frame, &mut output),
            Err(VERIFY_FAILED)
        );
        assert_eq!(output.metadata().unwrap().len(), 0);
    }

    #[test]
    #[ignore = "requires DASH_RUNTIME_FIXTURE pointing to a Valve package directory"]
    fn local_valve_vzip_packages_match_manifest() {
        let dir = std::path::PathBuf::from(std::env::var_os("DASH_RUNTIME_FIXTURE").unwrap());
        let raw = std::fs::read_to_string(dir.join(MANIFEST)).unwrap();
        let (version, packages) = wire::packages(&raw).unwrap();
        let mut count = 0;
        let mut compressed = 0;
        let mut expanded = 0;
        for item in std::fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            let name = item.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.contains(".zip.vz") {
                continue;
            }
            assert!(item.file_type().unwrap().is_file());
            let pkg = packages
                .iter()
                .find(|p| p.file.eq_ignore_ascii_case(&name))
                .unwrap_or_else(|| panic!("no VZip in manifest for {name}"));
            let mut input = File::open(item.path()).unwrap();
            let mut output = tempfile::tempfile().unwrap();
            let mut footer = [0; FOOTER];
            input.seek(SeekFrom::End(-(FOOTER as i64))).unwrap();
            input.read_exact(&mut footer).unwrap();
            let size = u64::from(read_u32_le(&footer, 4).unwrap());
            expand(pkg, &mut input, &mut output)
                .unwrap_or_else(|e| panic!("VZip {name} failed: {e}"));
            assert_eq!(output.metadata().unwrap().len(), size, "{name}");
            let mut magic = [0; 2];
            output.read_exact(&mut magic).unwrap();
            assert_eq!(&magic, b"PK", "{name}");
            compressed += input.metadata().unwrap().len();
            expanded += size;
            count += 1;
        }
        assert!(count > 0, "no .zip.vz files");
        eprintln!("Valve {version} verified {count} VZip packages, {compressed} B to {expanded} B");
    }
}
