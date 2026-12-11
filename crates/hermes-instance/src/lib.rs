//! Instance management: repository and groups, play time, content (mods/resource packs/shader
//! packs), `servers.dat`, server list ping, `options.txt` keybinds, icons and the resource pack
//! scanner. See `docs/04-java-and-instances.md` Part B and `docs/01-architecture.md` §5.
//!
//! Domain code never builds user-facing text: errors implement [`hermes_core::Localize`] and the
//! Fluent resources live in `locales/<locale>/hermes-instance.ftl`.

pub mod content;
pub mod datapack_library;
pub mod error;
pub mod fsutil;
pub mod icons;
pub mod keys;
pub mod lock;
pub mod modpack;
pub mod nbt;
pub mod options;
pub mod ping;
pub mod playtime;
pub mod repo;
pub mod scanner;
pub mod servers;
pub mod worlds;

pub use error::{InstanceError, Result};
pub use fsutil::Trash;
pub use icons::{IconLibrary, IconSource};
pub use lock::{InstanceLock, is_running};
pub use options::{OptionsFile, PendingOptions};
pub use playtime::PlaytimeTracker;
pub use repo::{
    DuplicateOptions, GROUP_NAME_MAX, Group, Groups, InstanceRepo, ListedInstance, LoadedInstance, NewInstance,
    validate_group_name,
};
pub use servers::{MergeReport, ServerEntry, ServerList, TexturePolicy, server_key};
pub use worlds::{BackupInfo, DataPack, GameMode, WorldInfo, WorldSummary};

/// Fluent resources shipped by this crate, for `hermes-app` to load.
pub const FLUENT_EN_US: &str = include_str!("../locales/en-US/hermes-instance.ftl");
pub const FLUENT_PT_BR: &str = include_str!("../locales/pt-BR/hermes-instance.ftl");

#[cfg(test)]
mod tests {
    fn ids(ftl: &str) -> std::collections::BTreeSet<&str> {
        ftl.lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with(' '))
            .filter_map(|l| l.split_once(" = ").map(|(k, _)| k.trim()))
            .collect()
    }

    #[test]
    fn locales_have_same_ids() {
        let en = ids(super::FLUENT_EN_US);
        assert!(en.iter().all(|i| i.starts_with("instance-")));
        assert_eq!(en, ids(super::FLUENT_PT_BR));
        assert!(en.contains("instance-scan-zip-bomb") && en.contains("instance-key-category-misc"));
    }
}
