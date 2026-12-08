//! Plugins (`plugins/`, Bukkit family) and mods (`mods/`, Fabric/Forge family) of a server:
//! list with metadata, enable/disable (`.disabled` suffix), remove (trash), add a local jar.
//!
//! Metadata is read **without executing anything**: `plugin.yml` / `paper-plugin.yml` with a
//! minimal YAML reader (top-level scalars and lists only), mod metadata through
//! `hermes_instance::content::metadata`. Archive limits apply (entries, file size).

use std::io::Read;
use std::path::{Path, PathBuf};

use hermes_instance::Trash;
use hermes_instance::content::{ModMetadata, read_mod_metadata};

use crate::error::{LocalServerError, Result, io_err};

pub const PLUGINS_DIR: &str = "plugins";
pub const MODS_DIR: &str = "mods";
pub const DISABLED_SUFFIX: &str = ".disabled";
const MAX_ENTRIES: usize = 100_000;
const MAX_YML_BYTES: u64 = 512 * 1024;

/// Where a jar goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentFolder {
    Plugins,
    Mods,
}

impl ContentFolder {
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Plugins => PLUGINS_DIR,
            Self::Mods => MODS_DIR,
        }
    }
}

/// Parsed `plugin.yml` / `paper-plugin.yml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginMeta {
    pub name: String,
    pub version: Option<String>,
    /// `api-version` (`1.20`, `'1.21'`).
    pub api_version: Option<String>,
    pub main: Option<String>,
    pub description: Option<String>,
    pub authors: Vec<String>,
    pub website: Option<String>,
    pub depend: Vec<String>,
    pub softdepend: Vec<String>,
    /// `provides`: other plugin names this plugin answers to.
    pub provides: Vec<String>,
    /// `folia-supported: true`.
    pub folia_supported: bool,
    /// Read from `paper-plugin.yml`.
    pub paper_plugin: bool,
}

/// A jar in `plugins/` or `mods/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentJar {
    pub file_name: String,
    pub path: PathBuf,
    pub enabled: bool,
    pub size: u64,
    pub plugin: Option<PluginMeta>,
    pub mods: Vec<ModMetadata>,
    /// The jar could not be read as a zip.
    pub damaged: bool,
    /// Mod ids this mod requires (`fabric.mod.json` / `quilt.mod.json` `depends`, mandatory
    /// `mods.toml` dependencies), loaders, Minecraft, Java and bundled (jar-in-jar) ones
    /// excluded. Empty for plugins (see [`PluginMeta::depend`]).
    pub mod_depends: Vec<String>,
}

impl ContentJar {
    /// Best display name.
    pub fn display_name(&self) -> String {
        if let Some(p) = &self.plugin {
            return p.name.clone();
        }
        if let Some(m) = self.mods.first() {
            return m.name.clone().unwrap_or_else(|| m.id.clone());
        }
        self.file_name.trim_end_matches(DISABLED_SUFFIX).trim_end_matches(".jar").to_owned()
    }
}

// --------------------------------------------------------------------------- tiny YAML

fn unquote(v: &str) -> String {
    let v = v.trim();
    let strip_comment = |s: &str| -> String {
        // ` #` starts a comment outside quotes.
        match s.find(" #") {
            Some(i) => s[..i].trim_end().to_owned(),
            None => s.to_owned(),
        }
    };
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        let inner = &v[1..v.len() - 1];
        return if v.starts_with('\'') {
            inner.replace("''", "'")
        } else {
            inner.replace("\\\"", "\"").replace("\\\\", "\\")
        };
    }
    strip_comment(v)
}

fn inline_list(v: &str) -> Option<Vec<String>> {
    let inner = v.trim().strip_prefix('[')?.strip_suffix(']')?;
    Some(inner.split(',').map(unquote).filter(|s| !s.is_empty()).collect())
}

enum YamlValue {
    Scalar(String),
    List(Vec<String>),
}

/// Top-level keys of a simple YAML document: scalars (plain/quoted, `|`/`>` blocks) and lists
/// (inline `[a, b]` or block `- a`). Nested maps are skipped.
fn top_level(text: &str) -> Vec<(String, YamlValue)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_end();
        i += 1;
        if line.is_empty()
            || line.starts_with(' ')
            || line.starts_with('\t')
            || line.starts_with('#')
            || line.starts_with("---")
        {
            continue;
        }
        let Some((key, rest)) = line.split_once(':') else { continue };
        let key = unquote(key);
        let rest = rest.trim();
        if rest.is_empty() {
            // Block list or nested map.
            let mut items = Vec::new();
            while i < lines.len()
                && (lines[i].starts_with(' ') || lines[i].starts_with('-') || lines[i].trim().is_empty())
            {
                let t = lines[i].trim();
                if let Some(item) = t.strip_prefix("- ") {
                    items.push(unquote(item));
                } else if t == "-" {
                    // empty item
                }
                i += 1;
            }
            out.push((key, YamlValue::List(items)));
        } else if rest.starts_with('|') || rest.starts_with('>') {
            let folded = rest.starts_with('>');
            let mut parts = Vec::new();
            while i < lines.len() && (lines[i].starts_with(' ') || lines[i].trim().is_empty()) {
                parts.push(lines[i].trim());
                i += 1;
            }
            let joined = parts.join(if folded { " " } else { "\n" });
            out.push((key, YamlValue::Scalar(joined.trim().to_owned())));
        } else if let Some(list) = inline_list(rest) {
            out.push((key, YamlValue::List(list)));
        } else {
            out.push((key, YamlValue::Scalar(unquote(rest))));
        }
    }
    out
}

/// Parses `plugin.yml` / `paper-plugin.yml` text. `None` without a `name`.
pub fn parse_plugin_yml(text: &str, paper_plugin: bool) -> Option<PluginMeta> {
    let mut m = PluginMeta { paper_plugin, ..PluginMeta::default() };
    for (k, v) in top_level(text.strip_prefix('\u{feff}').unwrap_or(text)) {
        let scalar = |v: &YamlValue| match v {
            YamlValue::Scalar(s) => Some(s.clone()).filter(|s| !s.is_empty()),
            YamlValue::List(l) => l.first().cloned(),
        };
        let list = |v: YamlValue| match v {
            YamlValue::Scalar(s) if s.is_empty() => Vec::new(),
            YamlValue::Scalar(s) => vec![s],
            YamlValue::List(l) => l,
        };
        match k.as_str() {
            "name" => m.name = scalar(&v).unwrap_or_default(),
            "version" => m.version = scalar(&v),
            "api-version" => m.api_version = scalar(&v),
            "main" => m.main = scalar(&v),
            "description" => m.description = scalar(&v),
            "website" => m.website = scalar(&v),
            "author" => m.authors.extend(list(v)),
            "authors" => m.authors.extend(list(v)),
            "depend" => m.depend = list(v),
            "softdepend" => m.softdepend = list(v),
            "provides" => m.provides = list(v),
            "folia-supported" => m.folia_supported = scalar(&v).is_some_and(|s| s == "true"),
            _ => {}
        }
    }
    m.authors.dedup();
    (!m.name.trim().is_empty()).then_some(m)
}

fn read_zip_text(zip: &mut zip::ZipArchive<std::io::BufReader<std::fs::File>>, name: &str) -> Option<String> {
    let f = zip.by_name(name).ok()?;
    if f.size() > MAX_YML_BYTES {
        return None;
    }
    let mut s = String::new();
    f.take(MAX_YML_BYTES).read_to_string(&mut s).ok()?;
    Some(s)
}

/// Reads plugin metadata from a jar (`paper-plugin.yml` preferred, then `plugin.yml`).
pub fn read_plugin_meta(jar: &Path) -> Result<Option<PluginMeta>> {
    let file = std::fs::File::open(jar).map_err(io_err(jar))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| LocalServerError::invalid("jar", e.to_string()))?;
    if zip.len() > MAX_ENTRIES {
        return Err(LocalServerError::LimitExceeded(format!("{} entries", zip.len())));
    }
    if let Some(t) = read_zip_text(&mut zip, "paper-plugin.yml")
        && let Some(m) = parse_plugin_yml(&t, true)
    {
        return Ok(Some(m));
    }
    Ok(read_zip_text(&mut zip, "plugin.yml").and_then(|t| parse_plugin_yml(&t, false)))
}

/// Jars of `plugins/` or `mods/` (enabled and `.disabled`), sorted by display name.
pub fn list(server_dir: &Path, folder: ContentFolder) -> Result<Vec<ContentJar>> {
    let dir = server_dir.join(folder.dir_name());
    let rd = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_err(&dir)(e)),
    };
    let mut out: Vec<ContentJar> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            let enabled = lower.ends_with(".jar");
            if !enabled && !lower.ends_with(&format!(".jar{DISABLED_SUFFIX}")) {
                return None;
            }
            let path = e.path();
            let plugin = read_plugin_meta(&path);
            let damaged = plugin.is_err();
            let plugin = plugin.ok().flatten();
            let mods = if folder == ContentFolder::Mods || plugin.is_none() {
                read_mod_metadata(&path).unwrap_or_default()
            } else {
                Vec::new()
            };
            let mod_depends = if !damaged && plugin.is_none() {
                read_mod_dependencies(&path).unwrap_or_default()
            } else {
                Vec::new()
            };
            Some(ContentJar {
                size: e.metadata().map(|m| m.len()).unwrap_or(0),
                file_name: name,
                path,
                enabled,
                plugin,
                mods,
                damaged,
                mod_depends,
            })
        })
        .collect();
    out.sort_by_key(|c| c.display_name().to_lowercase());
    Ok(out)
}

fn check_inside(server_dir: &Path, folder: ContentFolder, file_name: &str) -> Result<PathBuf> {
    hermes_instance::datapack_library::plain_name(file_name)
        .map_err(|_| LocalServerError::invalid("file name", file_name))?;
    Ok(server_dir.join(folder.dir_name()).join(file_name))
}

/// Enables (removes `.disabled`) or disables (adds it). Returns the new file name. Refuses
/// while running (the server holds the jar open) and when the target name exists.
pub fn set_enabled(
    server_dir: &Path,
    folder: ContentFolder,
    file_name: &str,
    enabled: bool,
    running: bool,
) -> Result<String> {
    if running {
        return Err(LocalServerError::Running);
    }
    let from = check_inside(server_dir, folder, file_name)?;
    if !from.is_file() {
        return Err(LocalServerError::NotFound(file_name.to_owned()));
    }
    let new_name = match (enabled, file_name.strip_suffix(DISABLED_SUFFIX)) {
        (true, Some(base)) => base.to_owned(),
        (false, None) => format!("{file_name}{DISABLED_SUFFIX}"),
        _ => return Ok(file_name.to_owned()),
    };
    let to = from.with_file_name(&new_name);
    if to.exists() {
        return Err(LocalServerError::AlreadyExists(new_name));
    }
    std::fs::rename(&from, &to).map_err(io_err(&to))?;
    Ok(new_name)
}

/// Moves a jar to the trash (refused while running).
pub fn remove(
    server_dir: &Path,
    folder: ContentFolder,
    file_name: &str,
    trash: &Trash,
    running: bool,
) -> Result<PathBuf> {
    if running {
        return Err(LocalServerError::Running);
    }
    let p = check_inside(server_dir, folder, file_name)?;
    if !p.is_file() {
        return Err(LocalServerError::NotFound(file_name.to_owned()));
    }
    Ok(trash.put(&p)?)
}

/// Copies a local jar into `plugins/`/`mods/` after checking it is a readable zip. Returns the
/// file name. Refuses to overwrite.
pub fn add_jar(server_dir: &Path, folder: ContentFolder, source: &Path, running: bool) -> Result<String> {
    if running {
        return Err(LocalServerError::Running);
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| LocalServerError::invalid("jar", source.display().to_string()))?;
    if !name.to_ascii_lowercase().ends_with(".jar") {
        return Err(LocalServerError::invalid("jar", name));
    }
    let dest = check_inside(server_dir, folder, &name)?;
    if dest.exists() {
        return Err(LocalServerError::AlreadyExists(name));
    }
    read_plugin_meta(source)?; // validates the zip structure and limits
    std::fs::create_dir_all(server_dir.join(folder.dir_name())).map_err(io_err(server_dir))?;
    std::fs::copy(source, &dest).map_err(io_err(&dest))?;
    Ok(name)
}

// ----------------------------------------------------------------------- mod dependencies

/// Dependency ids that are never content: the game, Java and the loaders themselves.
fn platform_mod_id(id: &str) -> bool {
    matches!(
        id,
        "minecraft"
            | "java"
            | "fabricloader"
            | "fabric-loader"
            | "quilt_loader"
            | "quilt_base"
            | "forge"
            | "neoforge"
            | "fml"
            | "javafml"
            | "lowcodefml"
            | "mixinextras"
    )
}

/// Fabric API module ids (`fabric-networking-api-v1`, legacy `fabric`) all come from the
/// `fabric-api` jar.
fn canonical_mod_id(id: &str) -> String {
    let id = id.trim().to_ascii_lowercase();
    if id == "fabric"
        || (id.starts_with("fabric-") && id != "fabric-api" && id != "fabric-language-kotlin" && !platform_mod_id(&id))
    {
        return "fabric-api".into();
    }
    id
}

fn fabric_depends(text: &str, quilt: bool) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return Vec::new() };
    // Bundled jars (`jars: [{file: "META-INF/jars/x-1.0.jar"}]`) satisfy their own dependency.
    let root = if quilt { v.get("quilt_loader").unwrap_or(&serde_json::Value::Null) } else { &v };
    let nested: Vec<String> = root
        .get("jars")
        .and_then(|j| j.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|j| j.get("file").and_then(|f| f.as_str()).or_else(|| j.as_str()))
                .map(|f| f.rsplit('/').next().unwrap_or(f).to_ascii_lowercase().replace('_', "-"))
                .collect()
        })
        .unwrap_or_default();
    let ids: Vec<String> = match root.get("depends") {
        Some(serde_json::Value::Object(m)) => m.keys().cloned().collect(),
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .filter(|d| d.get("optional").and_then(|o| o.as_bool()) != Some(true))
            .filter_map(|d| d.as_str().or_else(|| d.get("id").and_then(|i| i.as_str())))
            .map(|s| s.split(':').next_back().unwrap_or(s).to_owned())
            .collect(),
        _ => Vec::new(),
    };
    ids.into_iter()
        .filter(|id| !platform_mod_id(id))
        .filter(|id| {
            let norm = id.to_ascii_lowercase().replace('_', "-");
            !nested.iter().any(|n| n.starts_with(&format!("{norm}-")) || n.starts_with(&format!("{norm}.")))
        })
        .collect()
}

/// `[[dependencies.<modid>]]` entries that are mandatory (`mandatory = true` or
/// `type = "required"`) and needed on the server (`side` not `CLIENT`).
fn toml_depends(text: &str) -> Vec<String> {
    let Ok(v) = toml::from_str::<toml::Value>(text) else { return Vec::new() };
    let Some(deps) = v.get("dependencies").and_then(|d| d.as_table()) else { return Vec::new() };
    let mut out = Vec::new();
    for list in deps.values().filter_map(|l| l.as_array()) {
        for d in list {
            let Some(id) = d.get("modId").and_then(|i| i.as_str()) else { continue };
            let required = d.get("mandatory").and_then(|m| m.as_bool()) == Some(true)
                || d.get("type").and_then(|t| t.as_str()).is_some_and(|t| t.eq_ignore_ascii_case("required"));
            let client_only = d.get("side").and_then(|s| s.as_str()).is_some_and(|s| s.eq_ignore_ascii_case("CLIENT"));
            if required && !client_only && !platform_mod_id(id) {
                out.push(id.to_owned());
            }
        }
    }
    out
}

/// Mod ids a mod jar requires (see [`ContentJar::mod_depends`]). Reads only small metadata
/// files; executes nothing.
pub fn read_mod_dependencies(jar: &Path) -> Result<Vec<String>> {
    let file = std::fs::File::open(jar).map_err(io_err(jar))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| LocalServerError::invalid("jar", e.to_string()))?;
    if zip.len() > MAX_ENTRIES {
        return Err(LocalServerError::LimitExceeded(format!("{} entries", zip.len())));
    }
    let mut ids = Vec::new();
    if let Some(t) = read_zip_text(&mut zip, "fabric.mod.json") {
        ids.extend(fabric_depends(&t, false));
    } else if let Some(t) = read_zip_text(&mut zip, "quilt.mod.json") {
        ids.extend(fabric_depends(&t, true));
    } else {
        for name in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
            if let Some(t) = read_zip_text(&mut zip, name) {
                ids.extend(toml_depends(&t));
                break;
            }
        }
    }
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let c = canonical_mod_id(&id);
        if !c.is_empty() && !out.contains(&c) {
            out.push(c);
        }
    }
    // Deterministic order: JSON object key order depends on serde_json's `preserve_order`
    // feature, which feature unification may turn on in some builds.
    out.sort();
    Ok(out)
}

/// Lowercase letters and digits only: `Essentials X` ≈ `essentialsx`, `fabric-api` ≈ `Fabric API`.
pub fn normalize_name(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// A dependency declared by installed jars that no installed jar provides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingDependency {
    /// Plugin name (`depend`) or mod id.
    pub name: String,
    /// Display names of the jars that need it.
    pub needed_by: Vec<String>,
}

/// Names (normalized) every installed jar answers to: plugin names and `provides`, mod ids and
/// mod names (`fabric-api` also answers for its modules).
pub fn provided_names(jars: &[ContentJar]) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    for j in jars {
        if let Some(p) = &j.plugin {
            names.insert(normalize_name(&p.name));
            names.extend(p.provides.iter().map(|n| normalize_name(n)));
        }
        for m in &j.mods {
            names.insert(normalize_name(&canonical_mod_id(&m.id)));
            names.insert(normalize_name(&m.id));
            if let Some(n) = &m.name {
                names.insert(normalize_name(n));
            }
        }
    }
    names
}

/// Required dependencies of the enabled jars that nothing installed provides: plugin.yml /
/// paper-plugin.yml `depend` and mod metadata `depends`. In first-seen order.
pub fn missing_dependencies(jars: &[ContentJar]) -> Vec<MissingDependency> {
    let provided = provided_names(jars);
    let mut out: Vec<MissingDependency> = Vec::new();
    for j in jars.iter().filter(|j| j.enabled && !j.damaged) {
        let needs: Vec<&String> = match &j.plugin {
            Some(p) => p.depend.iter().collect(),
            None => j.mod_depends.iter().collect(),
        };
        for n in needs {
            let key = normalize_name(n);
            if key.is_empty() || provided.contains(&key) {
                continue;
            }
            let by = j.display_name();
            match out.iter_mut().find(|m| normalize_name(&m.name) == key) {
                Some(m) => {
                    if !m.needed_by.contains(&by) {
                        m.needed_by.push(by);
                    }
                }
                None => out.push(MissingDependency { name: n.clone(), needed_by: vec![by] }),
            }
        }
    }
    out
}

// ------------------------------------------------------------------------------- mod side

/// Where a mod runs, as declared by its metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModSide {
    /// Client and server (or not declared).
    Both,
    /// Client only: crashes or is ignored on a dedicated server.
    ClientOnly,
    ServerOnly,
}

/// `fabric.mod.json` `environment` (`*`, `client`, `server`).
fn fabric_side(text: &str) -> Option<ModSide> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let env = v.get("environment").and_then(|e| e.as_str()).or_else(|| {
        // Quilt: `minecraft.environment`.
        v.get("minecraft").and_then(|m| m.get("environment")).and_then(|e| e.as_str())
    })?;
    Some(match env {
        "client" => ModSide::ClientOnly,
        "server" | "dedicated_server" => ModSide::ServerOnly,
        _ => ModSide::Both,
    })
}

/// `mods.toml` / `neoforge.mods.toml`: `clientSideOnly = true` (Forge/NeoForge 1.20.4+) or
/// `displayTest = "IGNORE_ALL_VERSION"` (the convention of client-only mods) on the first mod.
fn toml_side(text: &str) -> Option<ModSide> {
    let v: toml::Value = toml::from_str(text).ok()?;
    let first = v.get("mods").and_then(|m| m.as_array()).and_then(|a| a.first());
    let get = |k: &str| first.and_then(|m| m.get(k)).or_else(|| v.get(k));
    if get("clientSideOnly").and_then(|b| b.as_bool()) == Some(true) {
        return Some(ModSide::ClientOnly);
    }
    if get("displayTest").and_then(|d| d.as_str()) == Some("IGNORE_ALL_VERSION") {
        return Some(ModSide::ClientOnly);
    }
    Some(ModSide::Both)
}

/// Side of a mod jar (`Both` when the metadata does not say). Reads only small metadata files
/// (archive limits apply); executes nothing.
pub fn mod_side(jar: &Path) -> Result<ModSide> {
    let file = std::fs::File::open(jar).map_err(io_err(jar))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| LocalServerError::invalid("jar", e.to_string()))?;
    if zip.len() > MAX_ENTRIES {
        return Err(LocalServerError::LimitExceeded(format!("{} entries", zip.len())));
    }
    for name in ["fabric.mod.json", "quilt.mod.json"] {
        if let Some(side) = read_zip_text(&mut zip, name).and_then(|t| fabric_side(&t)) {
            return Ok(side);
        }
    }
    for name in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
        if let Some(side) = read_zip_text(&mut zip, name).and_then(|t| toml_side(&t)) {
            return Ok(side);
        }
    }
    Ok(ModSide::Both)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    const PLUGIN_YML: &str = r#"# LuckPerms
name: LuckPerms
version: "5.4.102"
main: me.lucko.luckperms.bukkit.loader.BukkitLoaderPlugin
api-version: '1.13'
description: >
  A permissions plugin
  for Minecraft servers.
author: Luck
authors: [Luck, "Someone Else"]
website: https://luckperms.net # site
softdepend:
  - Vault
  - 'PlaceholderAPI'
depend: []
folia-supported: true
commands:
  lp:
    description: Manage permissions
    aliases: [luckperms]
permissions:
  luckperms.*:
    default: op
"#;

    #[test]
    fn parses_plugin_yml() {
        let m = parse_plugin_yml(PLUGIN_YML, false).unwrap();
        assert_eq!(m.name, "LuckPerms");
        assert_eq!(m.version.as_deref(), Some("5.4.102"));
        assert_eq!(m.api_version.as_deref(), Some("1.13"));
        assert_eq!(m.main.as_deref(), Some("me.lucko.luckperms.bukkit.loader.BukkitLoaderPlugin"));
        assert_eq!(m.description.as_deref(), Some("A permissions plugin for Minecraft servers."));
        assert_eq!(m.authors, vec!["Luck", "Someone Else"]);
        assert_eq!(m.website.as_deref(), Some("https://luckperms.net"));
        assert_eq!(m.softdepend, vec!["Vault", "PlaceholderAPI"]);
        assert!(m.depend.is_empty());
        assert!(m.folia_supported);
        assert!(parse_plugin_yml("version: 1\n", false).is_none());
    }

    fn jar(path: &Path, files: &[(&str, &str)]) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (n, c) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(c.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn list_toggle_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let server = tmp.path().join("srv");
        let plugins = server.join(PLUGINS_DIR);
        std::fs::create_dir_all(&plugins).unwrap();
        jar(&plugins.join("lp.jar"), &[("plugin.yml", PLUGIN_YML)]);
        jar(
            &plugins.join("paper.jar.disabled"),
            &[("paper-plugin.yml", "name: PaperOnly\nversion: 2\napi-version: '1.21'\n")],
        );
        std::fs::write(plugins.join("broken.jar"), b"not a zip").unwrap();
        std::fs::write(plugins.join("readme.txt"), b"x").unwrap();
        let l = list(&server, ContentFolder::Plugins).unwrap();
        assert_eq!(l.len(), 3);
        let names: Vec<String> = l.iter().map(ContentJar::display_name).collect();
        assert_eq!(names, vec!["broken", "LuckPerms", "PaperOnly"]);
        assert!(l[0].damaged);
        assert!(l[2].plugin.as_ref().unwrap().paper_plugin && !l[2].enabled);

        assert!(matches!(
            set_enabled(&server, ContentFolder::Plugins, "lp.jar", false, true),
            Err(LocalServerError::Running)
        ));
        assert_eq!(set_enabled(&server, ContentFolder::Plugins, "lp.jar", false, false).unwrap(), "lp.jar.disabled");
        assert_eq!(set_enabled(&server, ContentFolder::Plugins, "lp.jar.disabled", true, false).unwrap(), "lp.jar");
        assert!(set_enabled(&server, ContentFolder::Plugins, "../lp.jar", true, false).is_err());
        let trash = Trash::new(tmp.path().join("trash"));
        remove(&server, ContentFolder::Plugins, "lp.jar", &trash, false).unwrap();
        assert!(!plugins.join("lp.jar").exists());

        let src = tmp.path().join("new.jar");
        jar(&src, &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"m","version":"1.0","name":"Mod"}"#)]);
        assert_eq!(add_jar(&server, ContentFolder::Mods, &src, false).unwrap(), "new.jar");
        assert!(add_jar(&server, ContentFolder::Mods, &src, false).is_err());
        let mods = list(&server, ContentFolder::Mods).unwrap();
        assert_eq!(mods[0].display_name(), "Mod");
    }

    #[test]
    fn detects_mod_sides() {
        let tmp = tempfile::tempdir().unwrap();
        let p = |n: &str| tmp.path().join(n);
        jar(&p("sodium.jar"), &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"sodium","environment":"client"}"#)]);
        jar(&p("both.jar"), &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"x","environment":"*"}"#)]);
        jar(&p("srv.jar"), &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"x","environment":"server"}"#)]);
        jar(&p("quilt.jar"), &[("quilt.mod.json", r#"{"quilt_loader":{},"minecraft":{"environment":"client"}}"#)]);
        jar(
            &p("neo.jar"),
            &[("META-INF/neoforge.mods.toml", "modLoader=\"javafml\"\n[[mods]]\nmodId=\"emb\"\nclientSideOnly=true\n")],
        );
        jar(
            &p("forge.jar"),
            &[(
                "META-INF/mods.toml",
                "modLoader=\"javafml\"\n[[mods]]\nmodId=\"o\"\ndisplayTest=\"IGNORE_ALL_VERSION\"\n",
            )],
        );
        jar(&p("create.jar"), &[("META-INF/mods.toml", "modLoader=\"javafml\"\n[[mods]]\nmodId=\"create\"\n")]);
        jar(&p("none.jar"), &[("a.txt", "x")]);
        assert_eq!(mod_side(&p("sodium.jar")).unwrap(), ModSide::ClientOnly);
        assert_eq!(mod_side(&p("both.jar")).unwrap(), ModSide::Both);
        assert_eq!(mod_side(&p("srv.jar")).unwrap(), ModSide::ServerOnly);
        assert_eq!(mod_side(&p("quilt.jar")).unwrap(), ModSide::ClientOnly);
        assert_eq!(mod_side(&p("neo.jar")).unwrap(), ModSide::ClientOnly);
        assert_eq!(mod_side(&p("forge.jar")).unwrap(), ModSide::ClientOnly);
        assert_eq!(mod_side(&p("create.jar")).unwrap(), ModSide::Both);
        assert_eq!(mod_side(&p("none.jar")).unwrap(), ModSide::Both);
        std::fs::write(p("bad.jar"), b"nope").unwrap();
        assert!(mod_side(&p("bad.jar")).is_err());
    }
}
