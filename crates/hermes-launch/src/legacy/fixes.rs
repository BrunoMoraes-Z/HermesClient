//! Legacy fixes for versions before 1.6 (and 1.6.x, which still uses `skins.minecraft.net`):
//! a launcher-owned Java agent (`java/legacyfix/`, Apache-2.0, built from source in this
//! repository by `java/legacyfix/build.ps1`) added with `-javaagent` only for those versions.
//!
//! The agent rewrites the game's string constants that point at retired services to a private
//! `hermeslegacy:` URL scheme handled inside the JVM (no proxy, no listening socket):
//!
//! | Legacy URL | Answer |
//! |---|---|
//! | `s3.amazonaws.com/MinecraftSkins/`, `skins.minecraft.net/MinecraftSkins/`, `minecraft.net/skin/` | skin from the current profile/texture APIs, converted to the 64×32 layout |
//! | `…/MinecraftCloaks/`, `minecraft.net/cloak/get.jsp` | cape from the texture APIs |
//! | `s3.amazonaws.com/MinecraftResources/` | immediate 404: the game then installs the sounds/music the launcher placed in `resources/` (from the `pre-1.6` asset index) |
//! | `…/game/joinserver.jsp` | legacy online-mode join through `sessionserver.mojang.com/session/minecraft/join` (Microsoft accounts) |
//! | `snoop.minecraft.net`, `assets.minecraft.net` | immediate 404 (telemetry, release flag) |
//!
//! The dead S3 buckets answer `NoSuchBucket`, so anyone could register them again and feed the
//! game files; with the agent the game never contacts them. Skins are looked up by player name
//! (the account's own profile id is passed for Microsoft accounts), which also gives offline
//! accounts the skin of the real player with that name, as the original game did.
//! The game needs network access to `api.mojang.com`, `sessionserver.mojang.com` and
//! `textures.minecraft.net` for skins. When the sandbox gives it none (any network policy but
//! "Allow all", e.g. Strict), the launcher fetches the player's own skin and cape before the
//! launch ([`super::textures`]) and the agent serves them from `<instance>/launch/legacy-textures/`
//! (`textures=` option); other players then get the default skin.

use std::path::{Path, PathBuf};

use hermes_meta::AssetLayout;
use sha1::Digest;

use super::error::{Result, io_err};
use crate::account::Credentials;

/// The agent, built from `java/legacyfix/src` (see `build.ps1`).
pub const AGENT_JAR: &[u8] = include_bytes!("../../java/legacyfix/hermes-legacyfix.jar");

/// LaunchWrapper's entry point (Mojang's JSONs for pre-1.6 versions).
pub const LAUNCHWRAPPER_MAIN: &str = "net.minecraft.launchwrapper.Launch";
/// The launcher's applet-style entry point in the same jar (`LegacyLaunch.java`).
pub const APPLET_MAIN: &str = "dev.hermesclient.legacyfix.LegacyLaunch";

/// Does this (patched) client jar need the applet-style launch? True when it carries ModLoader
/// and no FML relauncher: under LaunchWrapper every class gets a `jar:` code source, and
/// ModLoader's `new File(codeSource.toURI())` fails with "URI is not hierarchical".
pub fn needs_applet_launch(client_jar: &Path) -> Result<bool> {
    Ok(super::jarmod::archive_contains(client_jar, "ModLoader.class")?
        && !super::jarmod::archive_contains(client_jar, "cpw/mods/fml/relauncher/FMLRelauncher.class")?)
}

/// Hosts the agent talks to (for allow-list network policies).
pub const AGENT_HOSTS: &[&str] = &["api.mojang.com", "sessionserver.mojang.com", "textures.minecraft.net"];

/// Do the fixes apply to a version with this asset layout? (`pre-1.6` resources and the
/// `legacy` virtual index of 1.6.x/1.7.2.)
pub fn applies(layout: AssetLayout, disabled: bool) -> bool {
    !disabled && matches!(layout, AssetLayout::MapToResources | AssetLayout::Virtual)
}

fn agent_sha1() -> String {
    hex::encode(sha1::Sha1::digest(AGENT_JAR))
}

/// Path of the agent relative to `<data>/libraries/` (versioned by content).
pub fn agent_rel_path() -> String {
    let v = &agent_sha1()[..12];
    format!("dev/hermesclient/hermes-legacyfix/{v}/hermes-legacyfix-{v}.jar")
}

/// Writes the embedded agent under `libraries` (read-only for the game, like every library) when
/// it is missing or differs. Returns its path.
pub fn install_agent(libraries: &Path) -> Result<PathBuf> {
    let dest = libraries.join(agent_rel_path());
    if std::fs::read(&dest).is_ok_and(|b| b == AGENT_JAR) {
        return Ok(dest);
    }
    let dir = dest.parent().unwrap_or(libraries);
    std::fs::create_dir_all(dir).map_err(io_err(dir))?;
    let tmp = tempfile::NamedTempFile::new_in(dir).map_err(io_err(dir))?;
    std::fs::write(tmp.path(), AGENT_JAR).map_err(io_err(tmp.path()))?;
    tmp.persist(&dest).map_err(|e| super::LegacyError::Io { path: dest.clone(), source: e.error })?;
    Ok(dest)
}

/// Placeholder (see `plan.rs`) for `<instance>/launch`, mapped like every path of the plan.
pub const LAUNCH_DIR_PLACEHOLDER: &str = "${hermes_launch_directory}";

/// The `-javaagent` argument, with the path as `${library_directory}` so that it is mapped like
/// every library (virtual drive under the sandbox). `local_textures`: the launcher fetched the
/// player's textures into `<instance>/launch/legacy-textures/` ([`super::textures`]); the option
/// is last because the agent reads the rest of the string as the folder.
pub fn agent_jvm_arg(credentials: &Credentials, local_textures: bool) -> String {
    let mut opts = Vec::new();
    let name = &credentials.name;
    if !name.is_empty() && name.len() <= 16 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        opts.push(format!("player={name}"));
        if !credentials.is_offline() {
            opts.push(format!("uuid={}", credentials.uuid.simple()));
        }
        if local_textures {
            opts.push(format!("textures={LAUNCH_DIR_PLACEHOLDER}/{}", super::textures::DIR_NAME));
        }
    }
    let mut arg = format!("-javaagent:${{library_directory}}/{}", agent_rel_path());
    if !opts.is_empty() {
        arg.push('=');
        arg.push_str(&opts.join(","));
    }
    arg
}

/// Digest of the agent sources, computed like `build.ps1` (sorted `/` paths; path, LF, contents
/// with CRLF → LF, LF).
pub fn sources_sha1(src: &Path) -> std::io::Result<String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for e in std::fs::read_dir(dir)? {
            let p = e?.path();
            if p.is_dir() {
                walk(&p, out)?;
            } else if p.extension().is_some_and(|x| x == "java") {
                out.push(p);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(src, &mut files)?;
    let mut rels: Vec<(String, PathBuf)> = files
        .into_iter()
        .map(|p| {
            let rel = p.strip_prefix(src).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            (rel, p)
        })
        .collect();
    rels.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut h = sha1::Sha1::new();
    for (rel, p) in rels {
        let text = std::fs::read_to_string(&p)?.replace("\r\n", "\n");
        h.update(rel.as_bytes());
        h.update(b"\n");
        h.update(text.as_bytes());
        h.update(b"\n");
    }
    Ok(hex::encode(h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn jar_entry(name: &str) -> Option<Vec<u8>> {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(AGENT_JAR)).ok()?;
        let mut e = z.by_name(name).ok()?;
        let mut buf = Vec::new();
        e.read_to_end(&mut buf).ok()?;
        Some(buf)
    }

    #[test]
    fn embedded_jar_is_built_from_the_current_sources() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("java/legacyfix/src");
        let expected = sources_sha1(&src).unwrap();
        let recorded = String::from_utf8(jar_entry("META-INF/hermes-legacyfix.sources.sha1").unwrap()).unwrap();
        assert_eq!(recorded.trim(), expected, "java/legacyfix sources changed: run java/legacyfix/build.ps1");
        let manifest = String::from_utf8(jar_entry("META-INF/MANIFEST.MF").unwrap()).unwrap();
        assert!(manifest.contains("Premain-Class: dev.hermesclient.legacyfix.Agent"));
        for class in [
            "dev/hermesclient/legacyfix/UrlRewriter.class",
            "dev/hermesclient/legacyfix/protocol/hermeslegacy/Handler.class",
        ] {
            let bytes = jar_entry(class).unwrap();
            // Java 7 class files (major 51): FML 1.6's ASM 4 scans every classpath jar.
            assert_eq!(&bytes[..4], &[0xCA, 0xFE, 0xBA, 0xBE]);
            assert_eq!(u16::from_be_bytes([bytes[6], bytes[7]]), 51, "{class}");
        }
    }

    #[test]
    fn agent_install_and_argument() {
        let d = tempfile::tempdir().unwrap();
        let p = install_agent(d.path()).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), AGENT_JAR);
        assert_eq!(install_agent(d.path()).unwrap(), p);
        std::fs::write(&p, b"tampered").unwrap();
        install_agent(d.path()).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), AGENT_JAR);

        let offline = Credentials::offline("Steve");
        let arg = agent_jvm_arg(&offline, false);
        assert!(arg.starts_with("-javaagent:${library_directory}/dev/hermesclient/hermes-legacyfix/"));
        assert!(arg.ends_with(".jar=player=Steve"), "{arg}");
        let mut msa = Credentials::offline("Alex_1");
        msa.user_type = crate::account::UserType::Msa;
        assert!(agent_jvm_arg(&msa, false).ends_with(&format!("player=Alex_1,uuid={}", msa.uuid.simple())));
        assert!(agent_jvm_arg(&msa, true).ends_with(&format!(
            "player=Alex_1,uuid={},textures=${{hermes_launch_directory}}/legacy-textures",
            msa.uuid.simple()
        )));
        let odd = Credentials::offline("name with,comma");
        assert!(agent_jvm_arg(&odd, false).ends_with(".jar"));
        assert!(agent_jvm_arg(&odd, true).ends_with(".jar"), "no player, no local textures");

        assert!(applies(AssetLayout::MapToResources, false));
        assert!(applies(AssetLayout::Virtual, false));
        assert!(!applies(AssetLayout::Modern, false));
        assert!(!applies(AssetLayout::MapToResources, true));
    }
}
