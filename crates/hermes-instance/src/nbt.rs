//! Own NBT reader/writer (big-endian), written from the public format specification.
//! Compounds keep insertion order and unknown tags. [`read`]/[`write`] handle raw NBT
//! (`servers.dat`); [`read_gzip`]/[`write_gzip`]/[`read_auto`] handle the GZIP-compressed files
//! (`level.dat`), with a bound on the decompressed size.

use crate::error::{InstanceError, Result};

const MAX_DEPTH: usize = 512;

#[derive(Debug, Clone, PartialEq)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List(List),
    Compound(Compound),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Tag {
    pub fn id(&self) -> u8 {
        match self {
            Tag::Byte(_) => 1,
            Tag::Short(_) => 2,
            Tag::Int(_) => 3,
            Tag::Long(_) => 4,
            Tag::Float(_) => 5,
            Tag::Double(_) => 6,
            Tag::ByteArray(_) => 7,
            Tag::String(_) => 8,
            Tag::List(_) => 9,
            Tag::Compound(_) => 10,
            Tag::IntArray(_) => 11,
            Tag::LongArray(_) => 12,
        }
    }
}

/// Homogeneous list. `elem_type` is kept even when empty (the game writes `0`/End for empty lists).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct List {
    pub elem_type: u8,
    pub items: Vec<Tag>,
}

/// Compound that preserves insertion order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Compound(pub Vec<(String, Tag)>);

impl Compound {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn get(&self, key: &str) -> Option<&Tag> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Tag> {
        self.0.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    /// Replaces in place, or appends at the end.
    pub fn insert(&mut self, key: impl Into<String>, value: Tag) {
        let key = key.into();
        match self.get_mut(&key) {
            Some(v) => *v = value,
            None => self.0.push((key, value)),
        }
    }
    pub fn remove(&mut self, key: &str) -> Option<Tag> {
        let pos = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(pos).1)
    }
    pub fn get_str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Tag::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn get_byte(&self, key: &str) -> Option<i8> {
        match self.get(key)? {
            Tag::Byte(b) => Some(*b),
            _ => None,
        }
    }
    /// Integer value of any integral tag (Byte/Short/Int/Long).
    pub fn get_i64(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Tag::Byte(v) => Some(i64::from(*v)),
            Tag::Short(v) => Some(i64::from(*v)),
            Tag::Int(v) => Some(i64::from(*v)),
            Tag::Long(v) => Some(*v),
            _ => None,
        }
    }
    pub fn get_compound(&self, key: &str) -> Option<&Compound> {
        match self.get(key)? {
            Tag::Compound(c) => Some(c),
            _ => None,
        }
    }
    pub fn get_compound_mut(&mut self, key: &str) -> Option<&mut Compound> {
        match self.get_mut(key)? {
            Tag::Compound(c) => Some(c),
            _ => None,
        }
    }
    /// String items of a list tag (`None` when missing or not a list).
    pub fn get_string_list(&self, key: &str) -> Option<Vec<String>> {
        match self.get(key)? {
            Tag::List(l) => Some(
                l.items.iter().filter_map(|t| if let Tag::String(s) = t { Some(s.clone()) } else { None }).collect(),
            ),
            _ => None,
        }
    }
    /// Replaces (or adds) a list of strings.
    pub fn set_string_list(&mut self, key: &str, items: Vec<String>) {
        self.insert(key, Tag::List(List { elem_type: 8, items: items.into_iter().map(Tag::String).collect() }));
    }
}

/// Named root (the name is usually empty).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NbtRoot {
    pub name: String,
    pub compound: Compound,
}

pub fn read(bytes: &[u8]) -> Result<NbtRoot> {
    let mut r = Reader { buf: bytes, pos: 0 };
    let id = r.u8()?;
    if id != 10 {
        return Err(nbt_err(format!("root must be TAG_Compound, found {id}")));
    }
    let name = r.string()?;
    let compound = r.compound(0)?;
    Ok(NbtRoot { name, compound })
}

pub fn write(root: &NbtRoot) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.push(10);
    write_string(&mut out, &root.name)?;
    write_compound(&mut out, &root.compound)?;
    Ok(out)
}

/// Upper bound of a decompressed NBT file (`level.dat` is a few KiB; this stops gzip bombs).
pub const MAX_DECOMPRESSED: u64 = 32 * 1024 * 1024;

/// `true` when `bytes` start with the GZIP magic.
pub fn is_gzip(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

/// Reads GZIP-compressed NBT (`level.dat`), refusing more than [`MAX_DECOMPRESSED`] bytes.
pub fn read_gzip(bytes: &[u8]) -> Result<NbtRoot> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(MAX_DECOMPRESSED + 1)
        .read_to_end(&mut out)
        .map_err(|e| nbt_err(format!("gzip: {e}")))?;
    if out.len() as u64 > MAX_DECOMPRESSED {
        return Err(InstanceError::LimitExceeded(format!("decompressed NBT larger than {MAX_DECOMPRESSED} bytes")));
    }
    read(&out)
}

/// Reads NBT that may or may not be GZIP-compressed.
pub fn read_auto(bytes: &[u8]) -> Result<NbtRoot> {
    if is_gzip(bytes) { read_gzip(bytes) } else { read(bytes) }
}

/// Writes GZIP-compressed NBT (the format of `level.dat`).
pub fn write_gzip(root: &NbtRoot) -> Result<Vec<u8>> {
    use std::io::Write;
    let raw = write(root)?;
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(&raw).map_err(|e| nbt_err(format!("gzip: {e}")))?;
    enc.finish().map_err(|e| nbt_err(format!("gzip: {e}")))
}

fn nbt_err(msg: impl Into<String>) -> InstanceError {
    InstanceError::Nbt(msg.into())
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|e| *e <= self.buf.len())
            .ok_or_else(|| nbt_err("unexpected end of data"))?;
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn arr<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(self.arr()?))
    }
    /// Array/list length, validated against the remaining bytes (each item ≥ `min_item` bytes).
    fn len(&mut self, min_item: usize) -> Result<usize> {
        let n = self.i32()?;
        let n = usize::try_from(n.max(0)).map_err(|_| nbt_err("invalid length"))?;
        if n.saturating_mul(min_item) > self.buf.len() - self.pos {
            return Err(nbt_err("declared length exceeds the data"));
        }
        Ok(n)
    }
    fn string(&mut self) -> Result<String> {
        let n = u16::from_be_bytes(self.arr()?) as usize;
        decode_mutf8(self.take(n)?)
    }
    fn compound(&mut self, depth: usize) -> Result<Compound> {
        if depth > MAX_DEPTH {
            return Err(nbt_err("nesting too deep"));
        }
        let mut c = Compound::new();
        loop {
            let id = self.u8()?;
            if id == 0 {
                return Ok(c);
            }
            let name = self.string()?;
            let tag = self.payload(id, depth + 1)?;
            c.0.push((name, tag));
        }
    }
    fn payload(&mut self, id: u8, depth: usize) -> Result<Tag> {
        if depth > MAX_DEPTH {
            return Err(nbt_err("nesting too deep"));
        }
        Ok(match id {
            1 => Tag::Byte(self.u8()? as i8),
            2 => Tag::Short(i16::from_be_bytes(self.arr()?)),
            3 => Tag::Int(self.i32()?),
            4 => Tag::Long(i64::from_be_bytes(self.arr()?)),
            5 => Tag::Float(f32::from_be_bytes(self.arr()?)),
            6 => Tag::Double(f64::from_be_bytes(self.arr()?)),
            7 => {
                let n = self.len(1)?;
                Tag::ByteArray(self.take(n)?.iter().map(|b| *b as i8).collect())
            }
            8 => Tag::String(self.string()?),
            9 => {
                let elem_type = self.u8()?;
                let n = self.len(if elem_type == 0 { 0 } else { 1 })?;
                if elem_type == 0 && n > 0 {
                    return Err(nbt_err("non-empty list of TAG_End"));
                }
                let mut items = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    items.push(self.payload(elem_type, depth + 1)?);
                }
                Tag::List(List { elem_type, items })
            }
            10 => Tag::Compound(self.compound(depth)?),
            11 => {
                let n = self.len(4)?;
                Tag::IntArray((0..n).map(|_| self.i32()).collect::<Result<_>>()?)
            }
            12 => {
                let n = self.len(8)?;
                Tag::LongArray((0..n).map(|_| Ok(i64::from_be_bytes(self.arr()?))).collect::<Result<_>>()?)
            }
            other => return Err(nbt_err(format!("unknown tag type: {other}"))),
        })
    }
}

fn write_len(out: &mut Vec<u8>, n: usize) -> Result<()> {
    let n = i32::try_from(n).map_err(|_| nbt_err("array too large"))?;
    out.extend_from_slice(&n.to_be_bytes());
    Ok(())
}

fn write_string(out: &mut Vec<u8>, s: &str) -> Result<()> {
    let enc = encode_mutf8(s);
    let n = u16::try_from(enc.len()).map_err(|_| nbt_err("string longer than 65535 bytes"))?;
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&enc);
    Ok(())
}

fn write_compound(out: &mut Vec<u8>, c: &Compound) -> Result<()> {
    for (k, v) in &c.0 {
        out.push(v.id());
        write_string(out, k)?;
        write_payload(out, v)?;
    }
    out.push(0);
    Ok(())
}

fn write_payload(out: &mut Vec<u8>, t: &Tag) -> Result<()> {
    match t {
        Tag::Byte(v) => out.push(*v as u8),
        Tag::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::ByteArray(v) => {
            write_len(out, v.len())?;
            out.extend(v.iter().map(|b| *b as u8));
        }
        Tag::String(s) => write_string(out, s)?,
        Tag::List(l) => {
            let elem = l.items.first().map(Tag::id).unwrap_or(l.elem_type);
            if l.items.iter().any(|i| i.id() != elem) {
                return Err(nbt_err("heterogeneous list"));
            }
            out.push(elem);
            write_len(out, l.items.len())?;
            for i in &l.items {
                write_payload(out, i)?;
            }
        }
        Tag::Compound(c) => write_compound(out, c)?,
        Tag::IntArray(v) => {
            write_len(out, v.len())?;
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
        Tag::LongArray(v) => {
            write_len(out, v.len())?;
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
    }
    Ok(())
}

/// Java "modified UTF-8": NUL as `C0 80`, supplementary chars as surrogate pairs (CESU-8).
fn encode_mutf8(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for unit in s.encode_utf16() {
        match unit {
            1..=0x7F => out.push(unit as u8),
            0 | 0x80..=0x7FF => {
                out.push(0xC0 | (unit >> 6) as u8);
                out.push(0x80 | (unit & 0x3F) as u8);
            }
            _ => {
                out.push(0xE0 | (unit >> 12) as u8);
                out.push(0x80 | ((unit >> 6) & 0x3F) as u8);
                out.push(0x80 | (unit & 0x3F) as u8);
            }
        }
    }
    out
}

fn decode_mutf8(b: &[u8]) -> Result<String> {
    let mut units = Vec::with_capacity(b.len());
    let mut i = 0;
    let bad = || nbt_err("invalid MUTF-8 string");
    while i < b.len() {
        let c = b[i];
        if c & 0x80 == 0 {
            units.push(u16::from(c));
            i += 1;
        } else if c & 0xE0 == 0xC0 {
            let c2 = *b.get(i + 1).ok_or_else(bad)?;
            units.push((u16::from(c & 0x1F) << 6) | u16::from(c2 & 0x3F));
            i += 2;
        } else if c & 0xF0 == 0xE0 {
            let c2 = *b.get(i + 1).ok_or_else(bad)?;
            let c3 = *b.get(i + 2).ok_or_else(bad)?;
            units.push((u16::from(c & 0x0F) << 12) | (u16::from(c2 & 0x3F) << 6) | u16::from(c3 & 0x3F));
            i += 3;
        } else if c & 0xF8 == 0xF0 {
            // Leniency: standard 4-byte UTF-8 (written by third-party tools).
            let rest = b.get(i..i + 4).ok_or_else(bad)?;
            let s = std::str::from_utf8(rest).map_err(|_| bad())?;
            units.extend(s.encode_utf16());
            i += 4;
        } else {
            return Err(bad());
        }
    }
    Ok(String::from_utf16_lossy(&units))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutf8_roundtrip() {
        for s in ["", "abc", "ção", "nul\0x", "emoji 😀"] {
            assert_eq!(decode_mutf8(&encode_mutf8(s)).unwrap(), s);
        }
        assert_eq!(encode_mutf8("\0"), vec![0xC0, 0x80]);
        assert_eq!(encode_mutf8("😀").len(), 6);
    }

    #[test]
    fn all_types_roundtrip() {
        let mut inner = Compound::new();
        inner.insert("s", Tag::Short(-2));
        let mut c = Compound::new();
        c.insert("b", Tag::Byte(-1));
        c.insert("i", Tag::Int(42));
        c.insert("l", Tag::Long(i64::MIN));
        c.insert("f", Tag::Float(1.5));
        c.insert("d", Tag::Double(-0.25));
        c.insert("ba", Tag::ByteArray(vec![1, -2, 3]));
        c.insert("str", Tag::String("olá".into()));
        c.insert("empty", Tag::List(List { elem_type: 0, items: vec![] }));
        c.insert("list", Tag::List(List { elem_type: 10, items: vec![Tag::Compound(inner)] }));
        c.insert("ia", Tag::IntArray(vec![1, 2]));
        c.insert("la", Tag::LongArray(vec![3]));
        let root = NbtRoot { name: String::new(), compound: c };
        let bytes = write(&root).unwrap();
        assert_eq!(read(&bytes).unwrap(), root);
        assert_eq!(write(&read(&bytes).unwrap()).unwrap(), bytes);
    }

    #[test]
    fn gzip_roundtrip_and_auto_detection() {
        let mut c = Compound::new();
        c.insert("LevelName", Tag::String("World".into()));
        c.set_string_list("Enabled", vec!["vanilla".into(), "file/a.zip".into()]);
        let root = NbtRoot { name: String::new(), compound: c };
        let gz = write_gzip(&root).unwrap();
        assert!(is_gzip(&gz));
        assert_eq!(read_gzip(&gz).unwrap(), root);
        assert_eq!(read_auto(&gz).unwrap(), root);
        assert_eq!(read_auto(&write(&root).unwrap()).unwrap(), root);
        assert_eq!(read_auto(&gz).unwrap().compound.get_string_list("Enabled").unwrap().len(), 2);
        assert!(read_gzip(&[0x1f, 0x8b, b'x', b'y']).is_err());
    }

    #[test]
    fn rejects_garbage() {
        assert!(read(&[]).is_err());
        assert!(read(&[1, 0, 0]).is_err());
        // compound with an IntArray declaring 2^30 items
        let bytes = [10, 0, 0, 11, 0, 1, b'x', 0x40, 0, 0, 0];
        assert!(read(&bytes).is_err());
    }
}
