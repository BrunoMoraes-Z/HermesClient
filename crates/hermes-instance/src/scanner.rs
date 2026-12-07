//! Resource pack scanner, initial version (`docs/02` §6.7 item 3).
//!
//! Static inspection only (zip directory + small headers); nothing is decoded by native parsers.
//! Findings are typed; the UI localizes them through [`Localize`].

use std::io::Read;
use std::path::{Path, PathBuf};

use hermes_core::{Localize, Message};

use crate::error::{InstanceError, Result, io_err};
use crate::fsutil::is_safe_relative;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Warning,
    High,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindingKind {
    /// Entry name with `..`, absolute path or drive letter (zip slip).
    PathTraversal,
    /// Executable/native code by extension or magic bytes.
    Executable,
    /// TTF/OTF font (parsed by FreeType natively). Informational.
    Font,
    /// Font file with anomalous size or wrong magic.
    AnomalousFont,
    /// `font/*.json` provider referencing a TTF font.
    TtfFontProvider,
    /// Core shader override (`assets/minecraft/shaders/core`).
    CoreShader,
    /// Single entry too large.
    OversizedEntry { size: u64 },
    /// Suspicious compression ratio / total size (zip bomb).
    ZipBomb { total: u64 },
    /// Too many entries.
    TooManyEntries { count: u64 },
    /// Archive could not be read.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub kind: FindingKind,
    pub severity: Severity,
    /// Entry path inside the pack (empty for pack-wide findings).
    pub entry: String,
}

impl Localize for Finding {
    fn message(&self) -> Message {
        let (id, extra): (&str, Option<(&str, u64)>) = match &self.kind {
            FindingKind::PathTraversal => ("instance-scan-path-traversal", None),
            FindingKind::Executable => ("instance-scan-executable", None),
            FindingKind::Font => ("instance-scan-font", None),
            FindingKind::AnomalousFont => ("instance-scan-anomalous-font", None),
            FindingKind::TtfFontProvider => ("instance-scan-ttf-provider", None),
            FindingKind::CoreShader => ("instance-scan-core-shader", None),
            FindingKind::OversizedEntry { size } => ("instance-scan-oversized-entry", Some(("size", *size))),
            FindingKind::ZipBomb { total } => ("instance-scan-zip-bomb", Some(("total", *total))),
            FindingKind::TooManyEntries { count } => ("instance-scan-too-many-entries", Some(("count", *count))),
            FindingKind::Unreadable => ("instance-scan-unreadable", None),
        };
        let mut m = Message::new(id).arg("entry", self.entry.clone());
        if let Some((k, v)) = extra {
            m = m.arg(k, v);
        }
        m
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub path: PathBuf,
    pub findings: Vec<Finding>,
}

impl ScanReport {
    pub fn max_severity(&self) -> Option<Severity> {
        self.findings.iter().map(|f| f.severity).max()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ScanLimits {
    pub max_entries: u64,
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
    pub max_ratio: u64,
    /// Font files larger than this are anomalous.
    pub max_font_bytes: u64,
}

impl Default for ScanLimits {
    fn default() -> Self {
        Self {
            max_entries: 100_000,
            max_entry_bytes: 128 * 1024 * 1024,
            max_total_bytes: 2 * 1024 * 1024 * 1024,
            max_ratio: 200,
            max_font_bytes: 16 * 1024 * 1024,
        }
    }
}

const EXEC_EXT: &[&str] = &[
    "exe", "dll", "so", "dylib", "jnilib", "bat", "cmd", "ps1", "psm1", "vbs", "js", "jse", "wsf", "msi", "scr",
    "com", "cpl", "sh", "jar", "class", "lnk", "hta", "app",
];
const FONT_EXT: &[&str] = &["ttf", "otf", "ttc", "otc", "woff", "woff2"];

fn ext(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn is_exec_magic(head: &[u8]) -> bool {
    head.starts_with(b"MZ")
        || head.starts_with(b"\x7fELF")
        || head.starts_with(&[0xCF, 0xFA, 0xED, 0xFE])
        || head.starts_with(&[0xCE, 0xFA, 0xED, 0xFE])
        || head.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE])
}

fn is_font_magic(head: &[u8]) -> bool {
    head.starts_with(&[0, 1, 0, 0])
        || head.starts_with(b"OTTO")
        || head.starts_with(b"true")
        || head.starts_with(b"ttcf")
        || head.starts_with(b"wOFF")
        || head.starts_with(b"wOF2")
}

struct Ctx<'a> {
    limits: &'a ScanLimits,
    findings: Vec<Finding>,
}

impl Ctx<'_> {
    fn push(&mut self, kind: FindingKind, severity: Severity, entry: &str) {
        self.findings.push(Finding { kind, severity, entry: entry.to_owned() });
    }

    /// Checks one entry. `head` = first bytes; `small_text` = content of small JSON files.
    fn entry(&mut self, name: &str, size: u64, compressed: u64, head: &[u8], small_text: Option<&str>) {
        let norm = name.replace('\\', "/");
        let lower = norm.to_ascii_lowercase();
        if !is_safe_relative(name.trim_end_matches('/')) {
            self.push(FindingKind::PathTraversal, Severity::Critical, name);
        }
        let e = ext(&lower);
        if EXEC_EXT.contains(&e.as_str()) || is_exec_magic(head) {
            self.push(FindingKind::Executable, Severity::High, name);
        }
        if FONT_EXT.contains(&e.as_str()) {
            self.push(FindingKind::Font, Severity::Info, name);
            if size > self.limits.max_font_bytes || size < 12 || (!head.is_empty() && !is_font_magic(head)) {
                self.push(FindingKind::AnomalousFont, Severity::High, name);
            }
        }
        if lower.starts_with("assets/minecraft/shaders/core/") && !lower.ends_with('/') {
            self.push(FindingKind::CoreShader, Severity::Warning, name);
        }
        if lower.contains("/font/")
            && e == "json"
            && small_text.is_some_and(|t| t.contains("\"ttf\"") || t.contains("minecraft:ttf"))
        {
            self.push(FindingKind::TtfFontProvider, Severity::Info, name);
        }
        if size > self.limits.max_entry_bytes {
            self.push(FindingKind::OversizedEntry { size }, Severity::Warning, name);
        }
        if compressed > 0 && size / compressed > self.limits.max_ratio && size > 10 * 1024 * 1024 {
            self.push(FindingKind::ZipBomb { total: size }, Severity::High, name);
        }
    }
}

/// Scans a resource pack (zip file or folder).
pub fn scan_resource_pack(path: &Path) -> Result<ScanReport> {
    scan_resource_pack_with(path, &ScanLimits::default())
}

pub fn scan_resource_pack_with(path: &Path, limits: &ScanLimits) -> Result<ScanReport> {
    let mut ctx = Ctx { limits, findings: Vec::new() };
    if path.is_dir() {
        scan_dir(path, path, &mut ctx, &mut 0)?;
    } else {
        scan_zip(path, &mut ctx)?;
    }
    Ok(ScanReport { path: path.to_owned(), findings: ctx.findings })
}

const SMALL_TEXT: u64 = 256 * 1024;

fn scan_zip(path: &Path, ctx: &mut Ctx<'_>) -> Result<()> {
    let file = std::fs::File::open(path).map_err(io_err(path))?;
    let mut zip = match zip::ZipArchive::new(std::io::BufReader::new(file)) {
        Ok(z) => z,
        Err(_) => {
            ctx.push(FindingKind::Unreadable, Severity::Warning, "");
            return Ok(());
        }
    };
    let count = zip.len() as u64;
    if count > ctx.limits.max_entries {
        ctx.push(FindingKind::TooManyEntries { count }, Severity::High, "");
        return Ok(());
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut f = match zip.by_index(i) {
            Ok(f) => f,
            Err(e) => {
                return Err(InstanceError::Zip { path: path.to_owned(), message: e.to_string() });
            }
        };
        let name = f.name().to_owned();
        let size = f.size();
        let compressed = f.compressed_size();
        total = total.saturating_add(size);
        let mut head = [0u8; 8];
        let mut head_len = 0;
        let mut text = None;
        if f.is_file() {
            if ext(&name) == "json" && size <= SMALL_TEXT {
                let mut buf = Vec::new();
                let _ = (&mut f).take(SMALL_TEXT).read_to_end(&mut buf);
                head_len = buf.len().min(8);
                head[..head_len].copy_from_slice(&buf[..head_len]);
                text = Some(String::from_utf8_lossy(&buf).into_owned());
            } else {
                head_len = (&mut f).take(8).read(&mut head).unwrap_or(0);
            }
        }
        ctx.entry(&name, size, compressed, &head[..head_len], text.as_deref());
    }
    if total > ctx.limits.max_total_bytes {
        ctx.push(FindingKind::ZipBomb { total }, Severity::High, "");
    }
    Ok(())
}

fn scan_dir(base: &Path, dir: &Path, ctx: &mut Ctx<'_>, count: &mut u64) -> Result<()> {
    for e in std::fs::read_dir(dir).map_err(io_err(dir))? {
        let e = e.map_err(io_err(dir))?;
        *count += 1;
        if *count > ctx.limits.max_entries {
            ctx.push(FindingKind::TooManyEntries { count: *count }, Severity::High, "");
            return Ok(());
        }
        let ft = e.file_type().map_err(io_err(e.path()))?;
        let rel = e.path().strip_prefix(base).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        if ft.is_symlink() {
            // A link inside a pack can point anywhere: treat like traversal.
            ctx.push(FindingKind::PathTraversal, Severity::Critical, &rel);
        } else if ft.is_dir() {
            scan_dir(base, &e.path(), ctx, count)?;
        } else {
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            let mut head = [0u8; 8];
            let mut n = 0;
            let mut text = None;
            if let Ok(mut f) = std::fs::File::open(e.path()) {
                if ext(&rel) == "json" && size <= SMALL_TEXT {
                    let mut buf = Vec::new();
                    let _ = f.take(SMALL_TEXT).read_to_end(&mut buf);
                    n = buf.len().min(8);
                    head[..n].copy_from_slice(&buf[..n]);
                    text = Some(String::from_utf8_lossy(&buf).into_owned());
                } else {
                    n = f.read(&mut head).unwrap_or(0);
                }
            }
            ctx.entry(&rel, size, 0, &head[..n], text.as_deref());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn detects_rules_in_zip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("pack.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        let files: &[(&str, &[u8])] = &[
            ("pack.mcmeta", br#"{"pack":{"pack_format":34,"description":"x"}}"#),
            ("../../evil.txt", b"x"),
            ("assets/minecraft/textures/a.png", b"MZ\x90\x00 fake exe"),
            ("assets/minecraft/font/custom.ttf", b"\x00\x01\x00\x00 a font file body"),
            ("assets/minecraft/font/fake.otf", b"not a font at all"),
            ("assets/minecraft/font/default.json", br#"{"providers":[{"type":"ttf","file":"minecraft:custom.ttf"}]}"#),
            ("assets/minecraft/shaders/core/rendertype_solid.fsh", b"void main(){}"),
        ];
        for (n, b) in files {
            z.start_file(*n, o).unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap();
        let r = scan_resource_pack(&p).unwrap();
        let has = |k: &FindingKind| r.findings.iter().any(|f| &f.kind == k);
        assert!(has(&FindingKind::PathTraversal));
        assert!(has(&FindingKind::Executable));
        assert!(has(&FindingKind::Font));
        assert!(has(&FindingKind::AnomalousFont));
        assert!(has(&FindingKind::TtfFontProvider));
        assert!(has(&FindingKind::CoreShader));
        assert_eq!(r.max_severity(), Some(Severity::Critical));
        assert_eq!(r.findings.iter().filter(|f| f.kind == FindingKind::AnomalousFont).count(), 1);
        let m = r.findings[0].message();
        assert!(m.id.starts_with("instance-scan-"));
    }

    #[test]
    fn clean_folder_pack_and_bomb_ratio() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("assets/minecraft/textures")).unwrap();
        std::fs::write(d.path().join("pack.mcmeta"), b"{}").unwrap();
        std::fs::write(d.path().join("assets/minecraft/textures/a.png"), b"\x89PNG....").unwrap();
        assert!(scan_resource_pack(d.path()).unwrap().findings.is_empty());

        let p = d.path().join("bomb.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("assets/x.bin", o).unwrap();
        z.write_all(&vec![0u8; 12 * 1024 * 1024]).unwrap();
        z.finish().unwrap();
        let r = scan_resource_pack(&p).unwrap();
        assert!(r.findings.iter().any(|f| matches!(f.kind, FindingKind::ZipBomb { .. })));
    }

    #[test]
    fn not_a_zip_is_reported() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.zip");
        std::fs::write(&p, b"garbage").unwrap();
        let r = scan_resource_pack(&p).unwrap();
        assert_eq!(r.findings[0].kind, FindingKind::Unreadable);
    }
}
