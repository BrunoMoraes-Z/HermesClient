//! Modrinth, CurseForge, Technic and FTB clients; modpack formats.
//!
//! Original implementation written from the public documentation only:
//! - Modrinth API v2 (<https://docs.modrinth.com/api/>) and the `.mrpack` specification;
//! - CurseForge API v1 "for Studios" (<https://docs.curseforge.com/rest-api/>);
//! - Technic Platform API / Solder (not officially documented; see `docs/03-integrations.md` §5.3);
//! - FTB (`api.feed-the-beast.com`), **experimental and read-only** (decision D11).
//!
//! Public API overview:
//! - [`model`]: shared types ([`ProjectType`], [`SearchQuery`], [`SearchHit`], [`ProjectDetails`], [`ProjectVersion`]…);
//! - [`ContentProvider`]: trait implemented by [`modrinth::ModrinthClient`] and [`curseforge::CurseForgeClient`];
//! - [`pack`]: safe parsing of `.mrpack` and CurseForge zips into a [`pack::PackPlan`];
//! - [`technic`], [`ftb`]: minimal clients;
//! - [`icons`]: icon URL per platform and the icon's key in the local library;
//! - [`hashes`]: sha1/sha512/MurmurHash2 (CurseForge fingerprint)/md5.
//!
//! User-facing text is never built here: errors implement [`hermes_core::Localize`] and plan
//! warnings are [`hermes_core::Message`]s (Fluent resources in `locales/`).

pub mod curseforge;
mod error;
pub mod ftb;
pub mod hashes;
pub mod icons;
pub mod model;
pub mod modrinth;
pub mod pack;
mod provider;
pub mod technic;
mod urlutil;

pub use error::{PlatformError, Result};
pub use hashes::FileHashes;
pub use model::{
    Dependency, DependencyKind, ManualDownload, Platform, ProjectDetails, ProjectType, ProjectVersion, ReleaseChannel,
    SearchHit, SearchQuery, SearchResults, SearchSort, SideSupport, VersionFile, VersionFilter,
};
pub use provider::ContentProvider;

/// Fluent resources shipped by this crate (`(locale tag, source)`), for `hermes-app` to load.
pub const FLUENT_RESOURCES: [(&str, &str); 2] = [
    ("en-US", include_str!("../locales/en-US/hermes-platforms.ftl")),
    ("pt-BR", include_str!("../locales/pt-BR/hermes-platforms.ftl")),
];
