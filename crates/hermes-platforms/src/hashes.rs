//! File hashes used for identification/provenance (`docs/02-sandbox.md` §6.2):
//! sha1/sha512 (Modrinth), MurmurHash2 fingerprint (CurseForge) and md5 (Technic Solder).

use std::io::{self, Read, Seek, SeekFrom};

use hermes_net::Hash;
use serde::{Deserialize, Serialize};
use sha1::Digest;

/// Known hashes of a file (lowercase hex).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileHashes {
    pub sha1: Option<String>,
    pub sha512: Option<String>,
    pub md5: Option<String>,
    /// CurseForge fingerprint (MurmurHash2, seed 1, whitespace stripped).
    pub murmur2: Option<u32>,
}

impl FileHashes {
    /// Computes sha1, sha512 and murmur2 of a buffer.
    pub fn compute(data: &[u8]) -> Self {
        Self {
            sha1: Some(hex::encode(sha1::Sha1::digest(data))),
            sha512: Some(hex::encode(sha2::Sha512::digest(data))),
            md5: None,
            murmur2: Some(curseforge_fingerprint(data)),
        }
    }

    /// Computes sha1, sha512 and murmur2 reading in blocks (two passes: murmur2 needs the
    /// normalized length before it starts).
    pub fn compute_reader<R: Read + Seek>(mut reader: R) -> io::Result<Self> {
        let start = reader.stream_position()?;
        let mut s1 = sha1::Sha1::new();
        let mut s512 = sha2::Sha512::new();
        let mut normalized_len: u64 = 0;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            s1.update(&buf[..n]);
            s512.update(&buf[..n]);
            normalized_len += buf[..n].iter().filter(|b| !is_cf_whitespace(**b)).count() as u64;
        }
        reader.seek(SeekFrom::Start(start))?;
        let murmur = murmur2_stream(&mut reader, normalized_len, &mut buf)?;
        Ok(Self {
            sha1: Some(hex::encode(s1.finalize())),
            sha512: Some(hex::encode(s512.finalize())),
            md5: None,
            murmur2: Some(murmur),
        })
    }

    /// Best hash for [`hermes_net::Downloader`] (sha512 > sha1).
    pub fn best_download_hash(&self) -> Option<Hash> {
        if let Some(h) = &self.sha512 {
            Some(Hash::Sha512(h.clone()))
        } else {
            self.sha1.as_ref().map(|h| Hash::Sha1(h.clone()))
        }
    }

    pub fn is_empty(&self) -> bool {
        self.sha1.is_none() && self.sha512.is_none() && self.md5.is_none() && self.murmur2.is_none()
    }
}

const M: u32 = 0x5bd1_e995;
const R: u32 = 24;
const SEED: u32 = 1;

/// Bytes ignored by the CurseForge fingerprint: tab, LF, CR and space.
#[inline]
pub fn is_cf_whitespace(b: u8) -> bool {
    matches!(b, 9 | 10 | 13 | 32)
}

/// 32-bit MurmurHash2 (public-domain algorithm by Austin Appleby).
pub fn murmur2(data: &[u8], seed: u32) -> u32 {
    let mut st = Murmur2::new(data.len() as u32, seed);
    st.update(data);
    st.finish()
}

/// CurseForge fingerprint: MurmurHash2 (seed 1) over the bytes without whitespace (9, 10, 13, 32).
pub fn curseforge_fingerprint(data: &[u8]) -> u32 {
    let normalized: Vec<u8> = data.iter().copied().filter(|b| !is_cf_whitespace(*b)).collect();
    murmur2(&normalized, SEED)
}

/// CurseForge fingerprint from a `Read + Seek` (two passes, constant memory).
pub fn curseforge_fingerprint_reader<R: Read + Seek>(mut reader: R) -> io::Result<u32> {
    let start = reader.stream_position()?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut len: u64 = 0;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += buf[..n].iter().filter(|b| !is_cf_whitespace(**b)).count() as u64;
    }
    reader.seek(SeekFrom::Start(start))?;
    murmur2_stream(&mut reader, len, &mut buf)
}

fn murmur2_stream<R: Read>(reader: &mut R, normalized_len: u64, buf: &mut [u8]) -> io::Result<u32> {
    // The algorithm takes the length as u32 (files > 4 GiB wrap, as in the reference implementation).
    let mut st = Murmur2::new(normalized_len as u32, SEED);
    let mut tmp = Vec::with_capacity(buf.len());
    loop {
        let n = reader.read(buf)?;
        if n == 0 {
            break;
        }
        tmp.clear();
        tmp.extend(buf[..n].iter().copied().filter(|b| !is_cf_whitespace(*b)));
        st.update(&tmp);
    }
    Ok(st.finish())
}

/// Incremental MurmurHash2 state (the total length must be known up front).
struct Murmur2 {
    h: u32,
    pending: [u8; 4],
    pending_len: usize,
}

impl Murmur2 {
    fn new(len: u32, seed: u32) -> Self {
        Self { h: seed ^ len, pending: [0; 4], pending_len: 0 }
    }

    fn mix(&mut self, chunk: [u8; 4]) {
        let mut k = u32::from_le_bytes(chunk);
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);
        self.h = self.h.wrapping_mul(M);
        self.h ^= k;
    }

    fn update(&mut self, mut data: &[u8]) {
        if self.pending_len > 0 {
            let take = (4 - self.pending_len).min(data.len());
            self.pending[self.pending_len..self.pending_len + take].copy_from_slice(&data[..take]);
            self.pending_len += take;
            data = &data[take..];
            if self.pending_len < 4 {
                return;
            }
            let chunk = self.pending;
            self.mix(chunk);
            self.pending_len = 0;
        }
        let (chunks, rest) = data.as_chunks::<4>();
        for c in chunks {
            self.mix(*c);
        }
        self.pending[..rest.len()].copy_from_slice(rest);
        self.pending_len = rest.len();
    }

    fn finish(mut self) -> u32 {
        let t = &self.pending;
        match self.pending_len {
            3 => {
                self.h ^= u32::from(t[2]) << 16;
                self.h ^= u32::from(t[1]) << 8;
                self.h ^= u32::from(t[0]);
                self.h = self.h.wrapping_mul(M);
            }
            2 => {
                self.h ^= u32::from(t[1]) << 8;
                self.h ^= u32::from(t[0]);
                self.h = self.h.wrapping_mul(M);
            }
            1 => {
                self.h ^= u32::from(t[0]);
                self.h = self.h.wrapping_mul(M);
            }
            _ => {}
        }
        let mut h = self.h;
        h ^= h >> 13;
        h = h.wrapping_mul(M);
        h ^= h >> 15;
        h
    }
}

/// Hex MD5 of a stream (Technic Solder publishes MD5).
pub fn md5_reader<R: Read>(mut reader: R) -> io::Result<String> {
    let mut h = md5::Md5::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Straightforward reference implementation (no incremental state) for comparison.
    fn reference(data: &[u8], seed: u32) -> u32 {
        let mut h = seed ^ data.len() as u32;
        let mut i = 0;
        while i + 4 <= data.len() {
            let mut k = u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
            k = k.wrapping_mul(M);
            k ^= k >> R;
            k = k.wrapping_mul(M);
            h = h.wrapping_mul(M) ^ k;
            i += 4;
        }
        let rem = &data[i..];
        if rem.len() >= 3 {
            h ^= u32::from(rem[2]) << 16;
        }
        if rem.len() >= 2 {
            h ^= u32::from(rem[1]) << 8;
        }
        if !rem.is_empty() {
            h ^= u32::from(rem[0]);
            h = h.wrapping_mul(M);
        }
        h ^= h >> 13;
        h = h.wrapping_mul(M);
        h ^ (h >> 15)
    }

    #[test]
    fn empty_file_fingerprint_is_known_value() {
        // Known CurseForge fingerprint of an empty (or whitespace-only) file.
        assert_eq!(curseforge_fingerprint(b""), 1_540_447_798);
        assert_eq!(curseforge_fingerprint(b" \t\r\n  "), 1_540_447_798);
    }

    #[test]
    fn known_murmur2_vectors() {
        // Published MurmurHash2 vectors (seed 0) and a reference cross-check.
        assert_eq!(murmur2(b"", 0), 0);
        assert_eq!(murmur2(b"a", 0), 0x9268_5f5e);
        assert_eq!(murmur2(b"abcd", 1), reference(b"abcd", 1));
    }

    #[test]
    fn whitespace_is_ignored() {
        assert_eq!(curseforge_fingerprint(b"a b\tc\nd\re"), curseforge_fingerprint(b"abcde"));
        assert_ne!(curseforge_fingerprint(b"abcde"), curseforge_fingerprint(b"abcdf"));
    }

    #[test]
    fn incremental_matches_reference_for_all_tails() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 31 % 251) as u8).collect();
        for len in 0..40 {
            assert_eq!(murmur2(&data[..len], 1), reference(&data[..len], 1), "len {len}");
        }
        assert_eq!(murmur2(&data, 1), reference(&data, 1));
    }

    #[test]
    fn reader_matches_buffer() {
        let data: Vec<u8> = (0..200_003u32).map(|i| (i % 97) as u8).collect();
        let a = curseforge_fingerprint(&data);
        let b = curseforge_fingerprint_reader(std::io::Cursor::new(&data)).unwrap();
        assert_eq!(a, b);
        let hs = FileHashes::compute_reader(std::io::Cursor::new(&data)).unwrap();
        assert_eq!(hs, FileHashes::compute(&data));
    }

    #[test]
    fn md5_known_vector() {
        assert_eq!(md5_reader(&b"abc"[..]).unwrap(), "900150983cd24fb0d6963f7d28e17f72");
    }
}
