//! Metadata: piston-meta, version JSON, asset index and mod loaders.
//!
//! Original implementation based on the public format specifications
//! (`docs/01-architecture.md` §6 and `docs/03-integrations.md` §3–4).
//!
//! Overview:
//! - [`manifest`]: `version_manifest_v2.json` and version ordering (always by manifest
//!   order / `releaseTime`, never by the shape of the id);
//! - [`version`]: version JSON (new `arguments` and legacy `minecraftArguments` formats),
//!   [`required_java_major`];
//! - [`rules`]: rule evaluation (OS, architecture, features) with [`RuleContext`];
//! - [`merge`]: `inheritsFrom` inheritance (loader profile on top of vanilla);
//! - [`library`]: Maven coordinates and library/native resolution for the current OS;
//! - [`assets`]: asset index (modern, `virtual`, `map_to_resources`);
//! - [`corrections`]: verified replacements for dead/`.pack.xz`-only legacy libraries;
//! - [`loaders`]: Fabric, Quilt, Forge and NeoForge version lists;
//! - [`client`]: [`MetaClient`], with an on-disk cache under `<data>/meta/`.
//!
//! User-facing text is never built here: errors implement [`hermes_core::Localize`] and the
//! Fluent resources live in `crates/hermes-meta/locales/<locale>/hermes-meta.ftl`.

pub mod assets;
pub mod client;
pub mod corrections;
pub mod error;
pub mod library;
pub mod loaders;
pub mod manifest;
pub mod merge;
pub mod rules;
pub mod version;

mod util;

pub use assets::{AssetIndex, AssetLayout, AssetObject};
pub use client::{CachePolicy, MetaClient, MetaEndpoints};
pub use corrections::{FmlLibrary, LibraryCorrection, LibraryCorrections, library_corrections};
pub use error::{MetaError, Result};
pub use library::{MavenCoord, ResolvedLibrary, maven_path, resolve_libraries};
pub use loaders::LoaderVersion;
pub use manifest::{ManifestVersion, VersionManifest, VersionType};
pub use merge::{MAX_INHERITANCE_DEPTH, merge_inherited, resolve_inheritance};
pub use rules::{Arch, Features, OsName, Rule, RuleAction, RuleContext, rules_allow};
pub use version::{Argument, Arguments, Library, VersionJson, required_java_major};
