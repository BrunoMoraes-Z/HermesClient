//! `inheritsFrom` inheritance: loader profile (child) on top of the base version (parent).
//!
//! Rules (`docs/01-architecture.md` §6.2):
//! 1. `mainClass`, `type`, `assets`/`assetIndex`, `javaVersion`, `logging`, dates: the
//!    child's value if present, else the parent's;
//! 2. the child's `minecraftArguments` replaces the parent's;
//! 3. `arguments.game` and `arguments.jvm`: parent + child concatenation;
//! 4. `libraries`: child first, then the parent's that do not collide with the child by
//!    `group:artifact[:classifier]` (the child wins). Duplicates *within* one JSON are kept
//!    (vanilla 1.12.2 lists LWJGL twice with different OS rules);
//! 5. `downloads`: the parent's, overridden by the child's entries (loader's own jar).

use std::collections::HashSet;

use crate::error::{MetaError, Result};
use crate::library::MavenCoord;
use crate::version::{Arguments, Library, VersionJson};

/// Maximum depth of an `inheritsFrom` chain.
pub const MAX_INHERITANCE_DEPTH: usize = 8;

fn library_key(lib: &Library) -> String {
    MavenCoord::parse(&lib.name)
        .map(|c| c.dedup_key())
        .unwrap_or_else(|_| lib.name.clone())
}

/// Merges a child on top of its parent. The result has the child's `id` and the parent's
/// `inheritsFrom` (usually `None`).
pub fn merge_inherited(parent: VersionJson, child: VersionJson) -> VersionJson {
    let child_keys: HashSet<String> = child.libraries.iter().map(library_key).collect();
    let mut libraries = child.libraries;
    libraries.extend(
        parent
            .libraries
            .into_iter()
            .filter(|l| !child_keys.contains(&library_key(l))),
    );

    let arguments = match (parent.arguments, child.arguments) {
        (None, None) => None,
        (Some(a), None) | (None, Some(a)) => Some(a),
        (Some(mut p), Some(c)) => {
            p.game.extend(c.game);
            p.jvm.extend(c.jvm);
            Some(Arguments {
                game: p.game,
                jvm: p.jvm,
            })
        }
    };

    let mut downloads = parent.downloads;
    downloads.extend(child.downloads);

    // assets and assetIndex go together: if the child sets either, prefer the child's.
    let (asset_index, assets) = if child.asset_index.is_some() || child.assets.is_some() {
        (
            child.asset_index.or(parent.asset_index),
            child.assets.or(parent.assets),
        )
    } else {
        (parent.asset_index, parent.assets)
    };

    VersionJson {
        id: child.id,
        inherits_from: parent.inherits_from,
        kind: child.kind.or(parent.kind),
        main_class: child.main_class.or(parent.main_class),
        minecraft_arguments: child.minecraft_arguments.or(parent.minecraft_arguments),
        arguments,
        libraries,
        asset_index,
        assets,
        downloads,
        java_version: child.java_version.or(parent.java_version),
        logging: child.logging.or(parent.logging),
        release_time: child.release_time.or(parent.release_time),
        time: child.time.or(parent.time),
        minimum_launcher_version: child
            .minimum_launcher_version
            .max(parent.minimum_launcher_version),
        compliance_level: child.compliance_level.or(parent.compliance_level),
        jar: child.jar.or(parent.jar),
    }
}

/// Resolves the whole `inheritsFrom` chain of `leaf`, fetching each parent with `fetch`.
/// Detects cycles and limits depth to [`MAX_INHERITANCE_DEPTH`].
pub fn resolve_inheritance<F>(leaf: VersionJson, mut fetch: F) -> Result<VersionJson>
where
    F: FnMut(&str) -> Result<VersionJson>,
{
    let mut chain = vec![leaf];
    let mut seen: HashSet<String> = HashSet::new();
    while let Some(parent_id) = next_parent(&chain, &mut seen)? {
        chain.push(fetch(&parent_id)?);
    }
    Ok(fold_chain(chain))
}

/// Next parent to fetch (or `None`), checking for cycles and depth.
pub(crate) fn next_parent(
    chain: &[VersionJson],
    seen: &mut HashSet<String>,
) -> Result<Option<String>> {
    let Some(last) = chain.last() else {
        return Ok(None);
    };
    seen.insert(last.id.clone());
    let Some(parent) = last.inherits_from.clone() else {
        return Ok(None);
    };
    if seen.contains(&parent) {
        return Err(MetaError::InheritanceCycle(parent));
    }
    if chain.len() > MAX_INHERITANCE_DEPTH {
        return Err(MetaError::InheritanceTooDeep(chain[0].id.clone()));
    }
    Ok(Some(parent))
}

/// `chain[0]` = leaf, last = root. Merges from the root down to the leaf.
pub(crate) fn fold_chain(mut chain: Vec<VersionJson>) -> VersionJson {
    let mut acc = chain.pop().unwrap_or_default();
    while let Some(child) = chain.pop() {
        acc = merge_inherited(acc, child);
    }
    acc
}
