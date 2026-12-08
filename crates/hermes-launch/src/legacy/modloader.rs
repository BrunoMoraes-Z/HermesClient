//! Risugami's ModLoader, ModLoaderMP and other user-supplied jar mods ("Add ModLoader jar").
//!
//! ModLoader was never published with a license allowing redistribution and has no official,
//! long-term download source (Risugami's original links were MediaFire/forum posts). Hermes does
//! **not** download it: the user adds the zip they obtained, and [`inspect_jar_mod`] validates it
//! (zip, `ModLoader.class` at the root or inside one top folder, version read from the class
//! constants) and recognises the archived official releases by SHA-256 ([`KNOWN_MODLOADER`],
//! digests published by the MCArchive project for Risugami's releases). [`add_jar_mod`] copies
//! it into `<instance>/jarmods/` and puts it in the right order:
//!
//! 1. ModLoader (`before_loader`, first),
//! 2. ModLoaderMP (`before_loader`, right after ModLoader),
//! 3. the loader's own jar mod (Forge ≤ 1.5.2, see [`super::forge`]),
//! 4. everything else (Forge client zips added by hand, other mods), in the order added.
//!
//! ModLoaderMP is different: its author allowed its archival on Modrinth, so
//! [`install_modloader_mp`] downloads the client zip from the Modrinth CDN, verified against
//! the SHA-1 and size published there ([`MODLOADER_MP`]).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use hermes_core::instance::{InstanceConfig, JarMod};
use hermes_core::{Localize, Message};
use hermes_net::{DownloadSpec, Downloader, Hash};
use sha2::Digest;
use tokio_util::sync::CancellationToken;

use super::error::{LegacyError, Result, io_err, net_err};
use super::fml::class_utf8_constants;
use super::jarmod::{MAX_ENTRY_BYTES, normalize_entry_name, open_archive, read_entry_from, sha1_file};

/// Folder of user-supplied jar mods, relative to the instance folder.
pub const JARMODS_DIR: &str = "jarmods";

/// An archived official ModLoader release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownModLoader {
    /// Minecraft version id as in Mojang's manifest (`1.2.5`, `b1.7.3`).
    pub game: &'static str,
    /// Original file name.
    pub file: &'static str,
    pub sha256: &'static str,
}

/// SHA-256 of Risugami's ModLoader zips as published on <https://mcarchive.net/mods/modloader>
/// (checked 2026-12-07; the 1.2.5 and b1.7.3 files were downloaded and re-hashed). Used only to
/// recognise a user-supplied file; Hermes never downloads ModLoader.
pub const KNOWN_MODLOADER: &[KnownModLoader] = &[
    KnownModLoader {
        game: "1.6.2",
        file: "ModLoader 1.6.2.zip",
        sha256: "0b14f5e261c9862989aa74313b59188cce10bea6724bae31130ce1e8e6a1c060",
    },
    KnownModLoader {
        game: "1.6.1",
        file: "ModLoader 1.6.1.zip",
        sha256: "95fc5afdd9cc14d85cb41225fb689d7994f5994287ed9595e192026c06e7b536",
    },
    KnownModLoader {
        game: "1.5.2",
        file: "ModLoader 1.5.2.zip",
        sha256: "0c355696c2f3ba405bb1f0f845dc51a6613c121eac25a6c7bc9d8046f2c941df",
    },
    KnownModLoader {
        game: "1.5.1",
        file: "ModLoader 1.5.1.zip",
        sha256: "af7d7bca70b8bc08c75e96ec90a25432682dfc825aa4fe35485dcb390b1f7014",
    },
    KnownModLoader {
        game: "1.5",
        file: "ModLoader 1.5.zip",
        sha256: "597d4d437a250986da84a9c7aee3ea653739608caf1d4a208f2006d8cbdfbc3d",
    },
    KnownModLoader {
        game: "1.4.7",
        file: "ModLoader 1.4.7.zip",
        sha256: "685ead73c19531cf24062c7536737663421ed4170cfa582baddbbf6cba1544d2",
    },
    KnownModLoader {
        game: "1.4.6",
        file: "ModLoader 1.4.6.zip",
        sha256: "f69b1f99b76c23cc1e076197375996e3b79feb369952ac692630f7b063709d5f",
    },
    KnownModLoader {
        game: "1.4.5",
        file: "ModLoader 1.4.5.zip",
        sha256: "885b62bde6231b04d0189a06b082edfa48ea1474f22a5502ab40288563036b42",
    },
    KnownModLoader {
        game: "1.4.4",
        file: "ModLoader 1.4.4.zip",
        sha256: "7d39b6d5e41bcd77edabd0aca3b43a10861a65ee9c2f9b358cedf8382d69c14e",
    },
    KnownModLoader {
        game: "1.4.2",
        file: "ModLoader 1.4.2.zip",
        sha256: "861324b55c40e4af622e2a987c3c20ed4eb869ea89a004c93222058e394baec4",
    },
    KnownModLoader {
        game: "1.3.2",
        file: "ModLoader 1.3.2.zip",
        sha256: "01a28a0a3d05634ce8745d34738b0617ddb285ad1584fb668874892c61e489eb",
    },
    KnownModLoader {
        game: "1.3.1",
        file: "ModLoader 1.3.1.zip",
        sha256: "511881d7432cf740b753180a645ca6abb7cd63d09813e0089485c125d52c09a0",
    },
    KnownModLoader {
        game: "1.2.5",
        file: "ModLoader 1.2.5.zip",
        sha256: "219370a86a15bfef8ff91f51fdd151e99391b771759183b19f72197452a28b79",
    },
    KnownModLoader {
        game: "1.2.4",
        file: "ModLoader 1.2.4.zip",
        sha256: "0f9bb79149f95061bee539a3120d820043e84ed8747e9ca98756fc34e40b7d7d",
    },
    KnownModLoader {
        game: "1.2.3",
        file: "ModLoader 1.2.3.zip",
        sha256: "3d3fbbd5cefe409c9c7328a57c4cd854e72d7a6dce6e829e2120c0ad5e1a5f63",
    },
    KnownModLoader {
        game: "1.1",
        file: "ModLoader 1.1.zip",
        sha256: "b56d925adc210773e4b2390f8189e16456910da4bcd4276b492bb382ea04f079",
    },
    KnownModLoader {
        game: "1.0",
        file: "ModLoader 1.0.0.zip",
        sha256: "0abd012bcfd536522d50ac642080d6164cd6cdc22629386a0e8e1fafa2e7cd99",
    },
    KnownModLoader {
        game: "b1.8.1",
        file: "ModLoader B1.8.1.zip",
        sha256: "4135de0b0fddf6f9b39761a5261b82dae278b311237ec1cd936911b0b133919e",
    },
    KnownModLoader {
        game: "b1.7.3",
        file: "ModLoader B1.7.3.zip",
        sha256: "78bc1107a2ae78334d1086c7f372601c141b53345f23ce73931ef318df5cf83e",
    },
    KnownModLoader {
        game: "b1.7.2",
        file: "ModLoader B1.7.2.zip",
        sha256: "2b4e0e19b817a464ef32042a12f3ba1d8e4db25a01a1bb19efe8a5d9713a003c",
    },
    KnownModLoader {
        game: "b1.6.6",
        file: "ModLoader B1.6.6.zip",
        sha256: "15262e652abcf8b925909e867821575cf25a17bc8217dbc281a20ce166a3f6b9",
    },
    KnownModLoader {
        game: "b1.6.5",
        file: "ModLoader B1.6.5.zip",
        sha256: "4d4ff139fca19feef2714a1cd00bd3a9d8007a1d9b76caf46259ae4310262417",
    },
    KnownModLoader {
        game: "b1.6.4",
        file: "ModLoader B1.6.4.zip",
        sha256: "fffb3f021b3bc5a0017e24d98786df63434f36f8a009553a2e410666156207e6",
    },
    KnownModLoader {
        game: "b1.5_01",
        file: "ModLoader B1.5_01v4.zip",
        sha256: "c20df06b803903de5f7768107c27c80bbdbeb896003a93391432cf29bb7110cd",
    },
    KnownModLoader {
        game: "b1.4_01",
        file: "ModLoader B1.4_01.zip",
        sha256: "a1fdf3b4698bfe1d29c8b9ec9f40905d9b436f19d9d630b4ace6b133cbf3560f",
    },
    KnownModLoader {
        game: "b1.3_01",
        file: "ModLoader B1.3_01v5.zip",
        sha256: "b628f9fa608888f4d3c47c360a9c40c5b7a32eba52e9679f717f613548edc2c0",
    },
    KnownModLoader {
        game: "b1.2_02",
        file: "ModLoader B1.2_02v4.zip",
        sha256: "c5b3a4d72da03fcee9f8359c4c37f79f8a574d8b5987a849c35cbd4f79c9a87b",
    },
];

/// A ModLoaderMP client zip archived on Modrinth (project `modloadermp`, uploaded by
/// ModrinthArchives with the author's permission).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModLoaderMpRelease {
    pub game: &'static str,
    pub version: &'static str,
    pub url: &'static str,
    pub sha1: &'static str,
    pub size: u64,
}

/// Client builds of ModLoaderMP (Modrinth API `project/modloadermp/version`, 2026-12-07).
pub const MODLOADER_MP: &[ModLoaderMpRelease] = &[
    ModLoaderMpRelease {
        game: "1.3.2",
        version: "1.3.2-v1",
        url: "https://cdn.modrinth.com/data/p0Ly0Akz/versions/I9Icv2Rh/ModLoaderMP%201.3.2%20v1.zip",
        sha1: "e686d821bbb0ce07084148b09c227b8569a9f08a",
        size: 28027,
    },
    ModLoaderMpRelease {
        game: "1.2.5",
        version: "1.2.5-v1",
        url: "https://cdn.modrinth.com/data/p0Ly0Akz/versions/UseKRn6l/ModLoaderMP%201.2.5%20v1.zip",
        sha1: "261e240d2aa2e467717ca2e0868578757a0f04f7",
        size: 26472,
    },
    ModLoaderMpRelease {
        game: "1.2.4",
        version: "1.2.4-v1",
        url: "https://cdn.modrinth.com/data/p0Ly0Akz/versions/j1pPDiVO/ModLoaderMP%201.2.4%20v1.zip",
        sha1: "cc2bf88662a1acc3f697b0bff20dd17c10faf5da",
        size: 26513,
    },
    ModLoaderMpRelease {
        game: "1.2.3",
        version: "1.2.3-v3",
        url: "https://cdn.modrinth.com/data/p0Ly0Akz/versions/sSyheTlL/ModLoaderMP%201.2.3%20v3.zip",
        sha1: "d3f735f1db9199acabdfce167a351b867ab4c515",
        size: 26322,
    },
    ModLoaderMpRelease {
        game: "1.1",
        version: "1.1-v4",
        url: "https://cdn.modrinth.com/data/p0Ly0Akz/versions/PnPp1Goh/ModLoaderMP%201.1%20v4.zip",
        sha1: "2c227752d020f2467c4d1fc49012716f9ade5d7b",
        size: 25300,
    },
];

/// The ModLoaderMP build for a Minecraft version, if one was archived.
pub fn modloader_mp_for(game: &str) -> Option<&'static ModLoaderMpRelease> {
    MODLOADER_MP.iter().find(|r| r.game == game)
}

/// What a jar mod is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JarModKind {
    ModLoader,
    ModLoaderMp,
    /// A Forge client/universal zip added by hand.
    Forge,
    Other,
}

/// Result of [`inspect_jar_mod`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JarModInfo {
    pub kind: JarModKind,
    /// Version text found in `ModLoader.class` (`1.2.5`, `Beta 1.7.3`).
    pub modloader_version: Option<String>,
    /// Minecraft version this build targets (`1.2.5`, `b1.7.3`), from the version text or the
    /// known-release table.
    pub game: Option<String>,
    /// Matches an archived official release ([`KNOWN_MODLOADER`]).
    pub known: Option<KnownModLoader>,
    /// Single top folder holding the classes (stripped when the file is added).
    pub root: Option<String>,
    pub class_count: usize,
    pub sha1: String,
    pub sha256: String,
}

/// Something the user should know after adding a jar mod (localized).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JarModNotice {
    /// The ModLoader build is for another Minecraft version.
    GameMismatch { file: String, built_for: String, instance: String },
    /// ModLoader was recognised as an archived official release.
    VerifiedRelease { file: String, game: String },
    /// Not a known release: works if the file is genuine.
    UnknownBuild { file: String },
    /// ModLoaderMP needs ModLoader, which the instance does not have yet.
    NeedsModLoader { file: String },
    /// An older ModLoader entry was replaced.
    Replaced { file: String },
    /// The classes were inside one folder of the zip; it was flattened.
    Flattened { file: String, folder: String },
}

impl Localize for JarModNotice {
    fn message(&self) -> Message {
        match self {
            Self::GameMismatch { file, built_for, instance } => Message::new("launch-legacy-jarmod-game-mismatch")
                .arg("file", file.as_str())
                .arg("built", built_for.as_str())
                .arg("game", instance.as_str()),
            Self::VerifiedRelease { file, game } => {
                Message::new("launch-legacy-jarmod-verified").arg("file", file.as_str()).arg("game", game.as_str())
            }
            Self::UnknownBuild { file } => {
                Message::new("launch-legacy-jarmod-unknown-build").arg("file", file.as_str())
            }
            Self::NeedsModLoader { file } => {
                Message::new("launch-legacy-jarmod-needs-modloader").arg("file", file.as_str())
            }
            Self::Replaced { file } => Message::new("launch-legacy-jarmod-replaced").arg("file", file.as_str()),
            Self::Flattened { file, folder } => {
                Message::new("launch-legacy-jarmod-flattened").arg("file", file.as_str()).arg("folder", folder.as_str())
            }
        }
    }
}

/// Fluent ids of [`JarModNotice`].
pub const NOTICE_IDS: &[&str] = &[
    "launch-legacy-jarmod-game-mismatch",
    "launch-legacy-jarmod-verified",
    "launch-legacy-jarmod-unknown-build",
    "launch-legacy-jarmod-needs-modloader",
    "launch-legacy-jarmod-replaced",
    "launch-legacy-jarmod-flattened",
];

/// `ModLoader 1.2.5` / `ModLoader Beta 1.7.3` / `ModLoader B1.7.3` → `(text, game id)`.
pub fn parse_modloader_version(constants: &[String]) -> Option<(String, String)> {
    for s in constants {
        let Some(rest) = s.strip_prefix("ModLoader ") else { continue };
        let rest = rest.trim();
        let (prefix, ver) = if let Some(v) = rest.strip_prefix("Beta ") {
            ("b", v)
        } else if let Some(v) = rest.strip_prefix("Alpha ") {
            ("a", v)
        } else if let Some(v) = rest.strip_prefix('B').filter(|v| v.starts_with(|c: char| c.is_ascii_digit())) {
            ("b", v)
        } else if let Some(v) = rest.strip_prefix('A').filter(|v| v.starts_with(|c: char| c.is_ascii_digit())) {
            ("a", v)
        } else {
            ("", rest)
        };
        let token: String = ver.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_').collect();
        if token.starts_with(|c: char| c.is_ascii_digit()) && token.contains('.') {
            // "1.5_01v4" → "1.5_01"
            let game = match token.find('v') {
                Some(i) if i > 0 => token[..i].to_owned(),
                _ => token.clone(),
            };
            let words = if rest.starts_with("Beta ") || rest.starts_with("Alpha ") { 2 } else { 1 };
            let shown = rest.split_whitespace().take(words).collect::<Vec<_>>().join(" ");
            return Some((shown, format!("{prefix}{game}")));
        }
    }
    None
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path).map_err(io_err(path))?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(io_err(path))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Reads and validates a jar mod (synchronous).
pub fn inspect_jar_mod(path: &Path) -> Result<JarModInfo> {
    let mut archive = open_archive(path)?;
    let names: Vec<String> = archive.file_names().filter_map(normalize_entry_name).collect();
    let classes: Vec<&String> = names.iter().filter(|n| n.ends_with(".class")).collect();
    if classes.is_empty() {
        return Err(LegacyError::InvalidArchive { path: path.to_owned(), detail: "no class files".into() });
    }
    // One top folder holding every class ("ModLoader 1.2.5/ModLoader.class").
    let root = {
        let first = classes[0].split_once('/').map(|(d, _)| d.to_owned());
        first.filter(|d| {
            classes.iter().all(|c| c.starts_with(&format!("{d}/")))
                && !d.eq_ignore_ascii_case("net")
                && !d.eq_ignore_ascii_case("forge")
        })
    };
    let prefix = root.as_ref().map(|r| format!("{r}/")).unwrap_or_default();
    let has = |n: &str| names.iter().any(|x| *x == format!("{prefix}{n}"));
    let kind = if has("ModLoaderMp.class") || has("ModLoaderMP.class") {
        JarModKind::ModLoaderMp
    } else if has("mod_MinecraftForge.class")
        || has("forge/MinecraftForge.class")
        || has("net/minecraftforge/common/MinecraftForge.class")
    {
        JarModKind::Forge
    } else if has("ModLoader.class") && has("BaseMod.class") {
        JarModKind::ModLoader
    } else {
        JarModKind::Other
    };
    let mut modloader_version = None;
    let mut game = None;
    if kind == JarModKind::ModLoader {
        let entry = format!("{prefix}ModLoader.class");
        let raw = archive
            .file_names()
            .find(|n| normalize_entry_name(n).as_deref() == Some(entry.as_str()))
            .map(str::to_owned);
        if let Some(raw) = raw
            && let Some(bytes) = read_entry_from(&mut archive, path, &raw, MAX_ENTRY_BYTES.min(8 * 1024 * 1024))?
            && let Some((text, g)) = parse_modloader_version(&class_utf8_constants(&bytes))
        {
            modloader_version = Some(text);
            game = Some(g);
        }
    }
    let sha256 = sha256_file(path)?;
    let known = KNOWN_MODLOADER.iter().find(|k| k.sha256 == sha256).copied();
    if game.is_none() {
        game = known.map(|k| k.game.to_owned());
    }
    Ok(JarModInfo {
        kind,
        modloader_version,
        game,
        known,
        root,
        class_count: classes.len(),
        sha1: sha1_file(path)?,
        sha256,
    })
}

fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '+') { c } else { '_' })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_owned();
    if cleaned.is_empty() { "jarmod.zip".into() } else { cleaned }
}

/// Copies `src` to `dest`, dropping the top folder `root` of every entry (raw copy, no inflate).
fn copy_flattened(src: &Path, root: &str, dest: &Path) -> Result<()> {
    let mut archive = open_archive(src)?;
    let file = std::fs::File::create(dest).map_err(io_err(dest))?;
    let mut w = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let prefix = format!("{root}/");
    let invalid =
        |e: &dyn std::fmt::Display| LegacyError::InvalidArchive { path: src.to_owned(), detail: e.to_string() };
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(|e| invalid(&e))?;
        let Some(name) = normalize_entry_name(entry.name()) else {
            return Err(invalid(&format!("unsafe entry name {:?}", entry.name())));
        };
        if entry.is_dir() || name.ends_with('/') {
            continue;
        }
        let Some(stripped) = name.strip_prefix(&prefix).filter(|s| !s.is_empty()) else { continue };
        let stripped = stripped.to_owned();
        w.raw_copy_file_rename(entry, stripped).map_err(|e| invalid(&e))?;
    }
    w.finish().map_err(|e| invalid(&e))?.flush().map_err(io_err(dest))?;
    Ok(())
}

/// Result of [`add_jar_mod`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedJarMod {
    pub jar_mod: JarMod,
    pub info: JarModInfo,
    pub notices: Vec<JarModNotice>,
}

fn is_kind(instance_dir: &Path, j: &JarMod, kind: JarModKind) -> bool {
    super::resolve_jar_mod_path(instance_dir, &j.path)
        .ok()
        .and_then(|p| inspect_jar_mod(&p).ok())
        .is_some_and(|i| i.kind == kind)
}

/// Inserts `jm` (of `kind`) into the ordered jar mod list (see the module docs).
pub fn insert_ordered(instance_dir: &Path, list: &mut Vec<JarMod>, mut jm: JarMod, kind: JarModKind) {
    match kind {
        JarModKind::ModLoader => {
            jm.before_loader = true;
            list.insert(0, jm);
        }
        JarModKind::ModLoaderMp => {
            jm.before_loader = true;
            let at = list
                .iter()
                .rposition(|j| j.before_loader && is_kind(instance_dir, j, JarModKind::ModLoader))
                .map_or(0, |i| i + 1);
            list.insert(at, jm);
        }
        JarModKind::Forge | JarModKind::Other => {
            jm.before_loader = false;
            list.push(jm);
        }
    }
}

/// "Add ModLoader / jar mod": validates `src`, copies it into `<instance>/jarmods/` and inserts it
/// into `cfg.jar_mods` in the right position. The caller saves `cfg`. Synchronous.
pub fn add_jar_mod(
    instance_dir: &Path,
    cfg: &mut InstanceConfig,
    src: &Path,
    source: Option<String>,
) -> Result<AddedJarMod> {
    let info = inspect_jar_mod(src)?;
    let display = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "jarmod.zip".into());
    let dir = instance_dir.join(JARMODS_DIR);
    std::fs::create_dir_all(&dir).map_err(io_err(&dir))?;
    let mut file_name = safe_file_name(&display);
    if !file_name.to_ascii_lowercase().ends_with(".zip") && !file_name.to_ascii_lowercase().ends_with(".jar") {
        file_name.push_str(".zip");
    }
    let mut dest = dir.join(&file_name);
    let mut n = 1;
    while dest.exists() {
        dest = dir.join(format!(
            "{}-{n}{}",
            Path::new(&file_name).file_stem().unwrap_or_default().to_string_lossy(),
            Path::new(&file_name).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default()
        ));
        n += 1;
    }
    let mut notices = Vec::new();
    if let Some(root) = &info.root {
        copy_flattened(src, root, &dest)?;
        notices.push(JarModNotice::Flattened { file: display.clone(), folder: root.clone() });
    } else {
        std::fs::copy(src, &dest).map_err(io_err(&dest))?;
    }
    let rel = format!("{JARMODS_DIR}/{}", dest.file_name().unwrap_or_default().to_string_lossy());
    let jar_mod = JarMod {
        path: rel,
        source: source.or(Some("user".into())),
        sha1: Some(sha1_file(&dest)?),
        enabled: true,
        before_loader: false,
    };

    match info.kind {
        JarModKind::ModLoader => {
            if let Some(k) = info.known {
                notices.push(JarModNotice::VerifiedRelease { file: display.clone(), game: k.game.to_owned() });
            } else {
                notices.push(JarModNotice::UnknownBuild { file: display.clone() });
            }
            let before = cfg.jar_mods.len();
            cfg.jar_mods.retain(|j| !(j.before_loader && is_kind(instance_dir, j, JarModKind::ModLoader)));
            if cfg.jar_mods.len() != before {
                notices.push(JarModNotice::Replaced { file: display.clone() });
            }
        }
        JarModKind::ModLoaderMp if !cfg.jar_mods.iter().any(|j| is_kind(instance_dir, j, JarModKind::ModLoader)) => {
            notices.push(JarModNotice::NeedsModLoader { file: display.clone() });
        }
        _ => {}
    }
    if let Some(g) = &info.game
        && *g != cfg.game.version
    {
        notices.push(JarModNotice::GameMismatch {
            file: display.clone(),
            built_for: g.clone(),
            instance: cfg.game.version.clone(),
        });
    }
    insert_ordered(instance_dir, &mut cfg.jar_mods, jar_mod.clone(), info.kind);
    let jar_mod = cfg.jar_mods.iter().find(|j| j.path == jar_mod.path).cloned().unwrap_or(jar_mod);
    Ok(AddedJarMod { jar_mod, info, notices })
}

/// Downloads the archived ModLoaderMP client for the instance's version (verified SHA-1 and
/// size) and adds it after ModLoader. The caller saves `cfg`.
pub async fn install_modloader_mp(
    downloader: &Downloader,
    instance_dir: &Path,
    cfg: &mut InstanceConfig,
    cancel: &CancellationToken,
) -> Result<AddedJarMod> {
    let release = modloader_mp_for(&cfg.game.version)
        .ok_or_else(|| LegacyError::ModLoaderMpUnavailable { game: cfg.game.version.clone() })?;
    let cache = tempfile::tempdir().map_err(io_err(std::env::temp_dir()))?;
    let file = cache.path().join(format!("ModLoaderMP {}.zip", release.version));
    let spec = DownloadSpec {
        url: release.url.into(),
        dest: file.clone(),
        hash: Some(Hash::Sha1(release.sha1.into())),
        size: Some(release.size),
    };
    downloader.download(&spec, cancel).await.map_err(net_err)?;
    let dir = instance_dir.to_owned();
    let mut owned = cfg.clone();
    let source = format!("modrinth:modloadermp/{}", release.version);
    let (added, owned) = tokio::task::spawn_blocking(move || -> Result<(AddedJarMod, InstanceConfig)> {
        let a = add_jar_mod(&dir, &mut owned, &file, Some(source))?;
        Ok((a, owned))
    })
    .await
    .map_err(|e| LegacyError::Io { path: PathBuf::new(), source: std::io::Error::other(e) })??;
    *cfg = owned;
    Ok(added)
}

/// Is ModLoader among the enabled jar mods? (synchronous)
pub fn has_modloader(instance_dir: &Path, cfg: &InstanceConfig) -> bool {
    cfg.jar_mods.iter().filter(|j| j.enabled).any(|j| is_kind(instance_dir, j, JarModKind::ModLoader))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy::fml::tests::fake_class;
    use crate::legacy::jarmod::tests::write_zip;

    fn cfg(game: &str) -> InstanceConfig {
        serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "instance": { "id": "old-1a2b", "name": "Old", "created": "2026-12-07T00:00:00Z" },
            "game": { "version": game }
        }))
        .unwrap()
    }

    #[test]
    fn modloader_version_strings() {
        let v = |s: &str| parse_modloader_version(&[s.to_owned()]);
        assert_eq!(v("ModLoader 1.2.5"), Some(("1.2.5".into(), "1.2.5".into())));
        assert_eq!(v("ModLoader Beta 1.7.3"), Some(("Beta 1.7.3".into(), "b1.7.3".into())));
        assert_eq!(v("ModLoader B1.5_01v4"), Some(("B1.5_01v4".into(), "b1.5_01".into())));
        assert_eq!(v("ModLoader 1.2.5 Initializing..."), Some(("1.2.5".into(), "1.2.5".into())));
        assert_eq!(v("ModLoader"), None);
        assert_eq!(v("ModLoader has failed"), None);
    }

    #[test]
    fn add_modloader_mp_and_forge_in_order() {
        let d = tempfile::tempdir().unwrap();
        let inst = d.path().join("inst");
        std::fs::create_dir_all(&inst).unwrap();
        let ml_class = fake_class(&["ModLoader 1.2.5", "BaseMod"]);
        let ml = d.path().join("ModLoader 1.2.5.zip");
        write_zip(&ml, &[("ModLoader.class", &ml_class), ("BaseMod.class", b"b")]);
        let mp = d.path().join("ModLoaderMP.zip");
        write_zip(&mp, &[("ModLoaderMp.class", b"mp"), ("BaseModMp.class", b"b")]);
        let forge = d.path().join("forge-client.zip");
        write_zip(&forge, &[("forge/MinecraftForge.class", b"f"), ("mod_MinecraftForge.class", b"m")]);
        let other = d.path().join("Optifine.zip");
        write_zip(&other, &[("Config.class", b"o")]);

        let mut c = cfg("1.2.5");
        let a = add_jar_mod(&inst, &mut c, &other, None).unwrap();
        assert_eq!(a.info.kind, JarModKind::Other);
        let a = add_jar_mod(&inst, &mut c, &mp, None).unwrap();
        assert!(a.notices.contains(&JarModNotice::NeedsModLoader { file: "ModLoaderMP.zip".into() }));
        let a = add_jar_mod(&inst, &mut c, &ml, None).unwrap();
        assert_eq!(a.info.kind, JarModKind::ModLoader);
        assert_eq!(a.info.game.as_deref(), Some("1.2.5"));
        assert!(a.notices.contains(&JarModNotice::UnknownBuild { file: "ModLoader 1.2.5.zip".into() }));
        let a = add_jar_mod(&inst, &mut c, &forge, None).unwrap();
        assert_eq!(a.info.kind, JarModKind::Forge);
        let order: Vec<(&str, bool)> = c.jar_mods.iter().map(|j| (j.path.as_str(), j.before_loader)).collect();
        assert_eq!(
            order,
            [
                ("jarmods/ModLoader 1.2.5.zip", true),
                ("jarmods/ModLoaderMP.zip", true),
                ("jarmods/Optifine.zip", false),
                ("jarmods/forge-client.zip", false)
            ]
        );
        assert!(c.jar_mods.iter().all(|j| j.sha1.as_deref().is_some_and(|s| s.len() == 40)));
        assert!(has_modloader(&inst, &c));

        // Re-adding ModLoader replaces the entry (new file name), still first.
        let a = add_jar_mod(&inst, &mut c, &ml, None).unwrap();
        assert!(a.notices.contains(&JarModNotice::Replaced { file: "ModLoader 1.2.5.zip".into() }));
        assert_eq!(c.jar_mods.len(), 4);
        assert_eq!(c.jar_mods[0].path, "jarmods/ModLoader 1.2.5-1.zip");
        assert_eq!(c.jar_mods[1].path, "jarmods/ModLoaderMP.zip");

        // Wrong game version.
        let mut b = cfg("b1.7.3");
        let a = add_jar_mod(&inst, &mut b, &ml, None).unwrap();
        assert!(matches!(a.notices.last(), Some(JarModNotice::GameMismatch { .. })));
    }

    #[test]
    fn nested_folder_is_flattened_and_garbage_refused() {
        let d = tempfile::tempdir().unwrap();
        let inst = d.path().join("inst");
        let nested = d.path().join("ml.zip");
        let ml_class = fake_class(&["ModLoader Beta 1.7.3"]);
        write_zip(
            &nested,
            &[
                ("ModLoader B1.7.3/", b""),
                ("ModLoader B1.7.3/ModLoader.class", &ml_class),
                ("ModLoader B1.7.3/BaseMod.class", b"b"),
            ],
        );
        let mut c = cfg("b1.7.3");
        let a = add_jar_mod(&inst, &mut c, &nested, None).unwrap();
        assert_eq!(a.info.root.as_deref(), Some("ModLoader B1.7.3"));
        assert_eq!(a.info.game.as_deref(), Some("b1.7.3"));
        let added = inst.join(&a.jar_mod.path);
        assert!(crate::legacy::jarmod::archive_contains(&added, "ModLoader.class").unwrap());
        assert!(!a.notices.iter().any(|n| matches!(n, JarModNotice::GameMismatch { .. })));

        let text = d.path().join("readme.zip");
        write_zip(&text, &[("readme.txt", b"hi")]);
        assert!(matches!(add_jar_mod(&inst, &mut c, &text, None), Err(LegacyError::InvalidArchive { .. })));
        let slip = d.path().join("slip.zip");
        write_zip(&slip, &[("../evil.class", b"x")]);
        assert!(add_jar_mod(&inst, &mut c, &slip, None).is_err());
    }

    #[test]
    fn tables_are_well_formed() {
        for k in KNOWN_MODLOADER {
            assert_eq!(k.sha256.len(), 64, "{}", k.file);
            assert!(k.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        for r in MODLOADER_MP {
            assert_eq!(r.sha1.len(), 40);
            assert!(r.url.starts_with("https://cdn.modrinth.com/"));
        }
        assert_eq!(modloader_mp_for("1.2.5").unwrap().version, "1.2.5-v1");
        assert!(modloader_mp_for("1.5.2").is_none());
    }
}
