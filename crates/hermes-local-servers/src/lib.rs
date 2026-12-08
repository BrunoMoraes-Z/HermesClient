//! Local servers: Minecraft servers that run on this PC, created, installed and managed by
//! Hermes (`docs/03-integrations.md` §11).
//!
//! Separate from `hermes-servers` (remote administration) because it runs processes through
//! `hermes-sandbox`, which `hermes-servers` must not depend on (`docs/01-architecture.md` §2.2).
//! It reuses `hermes-servers` for console parsing (`log_line`) and `§` codes (`text`),
//! `hermes-instance` for worlds, data packs, mod metadata, icons and the trash, and
//! `hermes-launch` only for the Forge 1.3.2–1.5.2 jar-mod merge and FML runtime files.
//!
//! Typical flow (UI side):
//! ```text
//! let catalog = Catalog::new(cache, meta);                  // versions / builds / resolve
//! let repo = ServerRepo::new(&dirs);                        // <data>/servers/<id>/hermes-server.toml
//! let mut cfg = repo.create(NewServer { .. })?;             // never accepts the EULA
//! let resolved = catalog.resolve(kind, &game, build).await?;
//! let rt = java::select_runtime(&dirs, &http, &cfg.java, resolved.java_major, resolved.java8_only, ..).await?;
//! Installer::new(dirs, downloader).install(&mut cfg, &dir, &resolved, Some(&rt), ..).await?; repo.save(&cfg)?;
//! repo.accept_eula(&cfg.id)?;                               // only after the user agreed
//! let req = process::start_command(&cfg, &dir, &rt, &dirs.root, eula::eula_required(..))?;
//! let server = manager.start(&cfg.id, req, &dir)?;          // events, send_command, stop, sample
//! ```
//!
//! No UI here: errors and issues implement [`hermes_core::Localize`] (Fluent ids
//! `localserver-*`, resources in `locales/<locale>/hermes-local-servers.ftl`).

pub mod catalog;
pub mod content;
pub mod deps;
pub mod error;
pub mod eula;
pub mod icon;
pub mod install;
pub mod java;
pub mod kind;
pub mod motd;
pub mod process;
pub mod properties;
pub mod schema;
pub mod server;
pub mod sources;
pub mod spawn;
pub mod worlds;

pub use catalog::{
    Artifact, Catalog, CatalogEndpoints, GameVersion, InstallPlan, Integrity, ResolvedServer, ServerBuild,
};
pub use error::{LocalServerError, Result};
pub use kind::{ContentSupport, ServerKind};
pub use process::{ExitReport, ResourceSample, RunningServer, ServerEvent, ServerManager, ServerState};
pub use properties::Properties;
pub use server::{LaunchTarget, ListedServer, NewServer, ServerConfig, ServerIsolation, ServerJava, ServerRepo};

/// Fluent resources shipped by this crate.
pub const FLUENT_EN_US: &str = include_str!("../locales/en-US/hermes-local-servers.ftl");
pub const FLUENT_PT_BR: &str = include_str!("../locales/pt-BR/hermes-local-servers.ftl");

#[cfg(test)]
mod locale_tests {
    use std::collections::BTreeSet;

    fn ids(ftl: &str) -> BTreeSet<&str> {
        ftl.lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with(' '))
            .filter_map(|l| l.split_once(" = ").map(|(k, _)| k.trim()))
            .collect()
    }

    /// Every `"localserver-…"` literal in the sources must exist in both locales.
    #[test]
    fn locales_have_the_same_ids_and_cover_emitted_messages() {
        let en = ids(super::FLUENT_EN_US);
        let pt = ids(super::FLUENT_PT_BR);
        assert_eq!(en, pt);
        assert!(en.iter().all(|i| i.starts_with("localserver-")));
        let sources =
            [include_str!("error.rs"), include_str!("schema.rs"), include_str!("motd.rs"), include_str!("process.rs")];
        for src in sources {
            for part in src.split('"').skip(1).step_by(2) {
                if part.starts_with("localserver-") && !part.ends_with('-') && !part.contains('{') {
                    assert!(en.contains(part), "missing Fluent id {part}");
                }
            }
        }
        for d in crate::schema::PROPERTIES {
            assert!(en.contains(d.description_id), "missing {}", d.description_id);
        }
    }
}
