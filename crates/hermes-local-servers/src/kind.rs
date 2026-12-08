//! Server software ("type") and what it can load.

use std::fmt;

use hermes_core::LoaderKind;
use serde::{Deserialize, Serialize};

/// Server software. Serialized in `hermes-server.toml` as kebab-case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ServerKind {
    /// Mojang's official server.
    Vanilla,
    /// PaperMC (Bukkit/Spigot/Paper plugins).
    Paper,
    /// PaperMC's regionized multithreading fork (only Folia-aware plugins).
    Folia,
    /// Paper fork with extra gameplay options.
    Purpur,
    /// Fabric server launcher (Fabric mods).
    Fabric,
    Forge,
    NeoForge,
    /// MohistMC hybrid: Forge (and NeoForge on 1.20.1+) mods + Bukkit plugins.
    Mohist,
    /// MohistMC hybrid on NeoForge.
    Youer,
    /// MohistMC hybrid on Fabric.
    Banner,
    /// Magma (MagmaMaintained builds): Forge mods + Bukkit plugins.
    Magma,
    /// Crucible (1.7.10, Thermos fork): Forge mods + Bukkit plugins.
    Crucible,
    /// Thermos (1.7.10, Cauldron fork; final builds 2018): Forge mods + Bukkit plugins.
    Thermos,
    /// Arclight on Forge.
    ArclightForge,
    /// Arclight on NeoForge.
    ArclightNeoForge,
    /// Arclight on Fabric.
    ArclightFabric,
}

/// What goes into `plugins/` and/or `mods/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentSupport {
    pub plugins: bool,
    pub mods: bool,
}

impl ServerKind {
    pub const ALL: [ServerKind; 16] = [
        Self::Vanilla,
        Self::Paper,
        Self::Folia,
        Self::Purpur,
        Self::Fabric,
        Self::Forge,
        Self::NeoForge,
        Self::Mohist,
        Self::Youer,
        Self::Banner,
        Self::Magma,
        Self::Crucible,
        Self::Thermos,
        Self::ArclightForge,
        Self::ArclightNeoForge,
        Self::ArclightFabric,
    ];

    /// Product name (not translated).
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Vanilla => "Vanilla",
            Self::Paper => "Paper",
            Self::Folia => "Folia",
            Self::Purpur => "Purpur",
            Self::Fabric => "Fabric",
            Self::Forge => "Forge",
            Self::NeoForge => "NeoForge",
            Self::Mohist => "Mohist",
            Self::Youer => "Youer",
            Self::Banner => "Banner",
            Self::Magma => "Magma",
            Self::Crucible => "Crucible",
            Self::Thermos => "Thermos",
            Self::ArclightForge => "Arclight (Forge)",
            Self::ArclightNeoForge => "Arclight (NeoForge)",
            Self::ArclightFabric => "Arclight (Fabric)",
        }
    }

    /// Stable slug (same as the serialized form).
    pub fn slug(self) -> &'static str {
        match self {
            Self::Vanilla => "vanilla",
            Self::Paper => "paper",
            Self::Folia => "folia",
            Self::Purpur => "purpur",
            Self::Fabric => "fabric",
            Self::Forge => "forge",
            Self::NeoForge => "neo-forge",
            Self::Mohist => "mohist",
            Self::Youer => "youer",
            Self::Banner => "banner",
            Self::Magma => "magma",
            Self::Crucible => "crucible",
            Self::Thermos => "thermos",
            Self::ArclightForge => "arclight-forge",
            Self::ArclightNeoForge => "arclight-neo-forge",
            Self::ArclightFabric => "arclight-fabric",
        }
    }

    /// Mod/plugin hybrids (Bukkit API on top of a mod loader).
    pub fn is_hybrid(self) -> bool {
        matches!(
            self,
            Self::Mohist
                | Self::Youer
                | Self::Banner
                | Self::Magma
                | Self::Crucible
                | Self::Thermos
                | Self::ArclightForge
                | Self::ArclightNeoForge
                | Self::ArclightFabric
        )
    }

    /// Labelled "experimental" in the UI: third-party hybrids with partial plugin/mod
    /// compatibility.
    pub fn is_experimental(self) -> bool {
        self.is_hybrid()
    }

    pub fn content(self) -> ContentSupport {
        let plugins = matches!(self, Self::Paper | Self::Folia | Self::Purpur) || self.is_hybrid();
        ContentSupport { plugins, mods: self.mod_loader().is_some() }
    }

    /// Mod loader whose mods this server loads (`mods/`).
    pub fn mod_loader(self) -> Option<LoaderKind> {
        Some(match self {
            Self::Fabric | Self::Banner | Self::ArclightFabric => LoaderKind::Fabric,
            Self::Forge | Self::Mohist | Self::Magma | Self::Crucible | Self::Thermos | Self::ArclightForge => {
                LoaderKind::Forge
            }
            Self::NeoForge | Self::Youer | Self::ArclightNeoForge => LoaderKind::NeoForge,
            Self::Vanilla | Self::Paper | Self::Folia | Self::Purpur => return None,
        })
    }

    /// Modrinth `loaders` values accepted for **plugins** (most specific first).
    pub fn modrinth_plugin_loaders(self) -> &'static [&'static str] {
        match self {
            Self::Paper => &["paper", "spigot", "bukkit"],
            Self::Purpur => &["purpur", "paper", "spigot", "bukkit"],
            // Folia rejects plugins that do not declare `folia-supported`.
            Self::Folia => &["folia"],
            k if k.is_hybrid() => &["spigot", "bukkit"],
            _ => &[],
        }
    }

    /// Modrinth `loaders` values accepted for **mods**.
    pub fn modrinth_mod_loaders(self) -> &'static [&'static str] {
        match self.mod_loader() {
            Some(LoaderKind::Fabric) => &["fabric"],
            Some(LoaderKind::Forge) => &["forge"],
            Some(LoaderKind::NeoForge) => &["neoforge"],
            _ => &[],
        }
    }

    /// Hangar platform (`PAPER`) when Hangar plugins apply.
    pub fn hangar_platform(self) -> Option<&'static str> {
        matches!(self, Self::Paper | Self::Purpur).then_some("PAPER")
    }
}

impl fmt::Display for ServerKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_families() {
        assert_eq!(ServerKind::Paper.content(), ContentSupport { plugins: true, mods: false });
        assert_eq!(ServerKind::Fabric.content(), ContentSupport { plugins: false, mods: true });
        assert_eq!(ServerKind::Mohist.content(), ContentSupport { plugins: true, mods: true });
        assert_eq!(ServerKind::Vanilla.content(), ContentSupport { plugins: false, mods: false });
        assert_eq!(ServerKind::Youer.modrinth_mod_loaders(), &["neoforge"]);
        assert_eq!(ServerKind::Folia.modrinth_plugin_loaders(), &["folia"]);
        assert_eq!(ServerKind::Folia.hangar_platform(), None);
    }

    #[test]
    fn slug_matches_serde() {
        for k in ServerKind::ALL {
            let s = toml::Value::try_from(k).unwrap();
            assert_eq!(s.as_str(), Some(k.slug()));
        }
    }
}
