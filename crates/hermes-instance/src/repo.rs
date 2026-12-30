//! Instance repository (`<data>/instances/<id>/`) and groups (`<data>/groups.toml`).

use std::path::{Path, PathBuf};

use hermes_core::instance::{
    GameSpec, INSTANCE_SCHEMA_VERSION, InstanceMeta, JavaSettings, LaunchSettings, LoaderSpec, SandboxSettings,
    SourceSpec, WindowSettings,
};
use hermes_core::{GroupId, InstanceConfig, InstanceId, LoaderKind};
use hermes_store::DataDirs;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::error::{InstanceError, NameProblem, Result, io_err};
use crate::fsutil::{CopyMode, Trash, copy_tree, random_suffix};
use crate::lock::ensure_not_running;

pub const INSTANCE_FILE: &str = "instance.toml";
pub const GAME_DIR: &str = ".minecraft";
pub const PLAYTIME_FILE: &str = "playtime.toml";
pub const GROUPS_FILE: &str = "groups.toml";
pub const GROUPS_SCHEMA_VERSION: u32 = 1;

/// Instance loaded from disk.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedInstance {
    pub id: InstanceId,
    pub dir: PathBuf,
    pub config: InstanceConfig,
    /// `schema_version` newer than supported (app downgrade): never rewrite.
    pub read_only: bool,
    /// Source schema version when a migration ran on load.
    pub migrated_from: Option<u32>,
}

impl LoadedInstance {
    /// `gameDir` (`<instance>/.minecraft`).
    pub fn game_dir(&self) -> PathBuf {
        self.dir.join(GAME_DIR)
    }
}

/// Listing item: broken instances don't take the whole list down.
#[derive(Debug)]
pub enum ListedInstance {
    Ok(Box<LoadedInstance>),
    Broken { dir: PathBuf, error: InstanceError },
}

/// Creation parameters.
#[derive(Debug, Clone)]
pub struct NewInstance {
    pub name: String,
    pub group: Option<GroupId>,
    pub icon: Option<String>,
    pub game_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub source: Option<SourceSpec>,
}

impl NewInstance {
    pub fn vanilla(name: impl Into<String>, game_version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            group: None,
            icon: None,
            game_version: game_version.into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            source: None,
        }
    }
}

/// Options of the "Copy instance" dialog (`docs/04` §5.3).
#[derive(Debug, Clone)]
pub struct DuplicateOptions {
    pub new_name: String,
    pub group: Option<GroupId>,
    pub copy_worlds: bool,
    pub copy_screenshots: bool,
    pub copy_logs: bool,
    pub copy_servers: bool,
    pub copy_options: bool,
    /// "Keep history" of play time (§9.1). Default: reset.
    pub keep_playtime: bool,
}

impl DuplicateOptions {
    pub fn new(new_name: impl Into<String>) -> Self {
        Self {
            new_name: new_name.into(),
            group: None,
            copy_worlds: true,
            copy_screenshots: true,
            copy_logs: false,
            copy_servers: true,
            copy_options: true,
            keep_playtime: false,
        }
    }
}

/// Access to instances and groups under a data root.
#[derive(Debug, Clone)]
pub struct InstanceRepo {
    dirs: DataDirs,
}

impl InstanceRepo {
    pub fn new(dirs: DataDirs) -> Self {
        Self { dirs }
    }

    pub fn dirs(&self) -> &DataDirs {
        &self.dirs
    }

    pub fn trash(&self) -> Trash {
        Trash::for_data(&self.dirs)
    }

    pub fn instance_dir(&self, id: &InstanceId) -> PathBuf {
        self.dirs.instance(id)
    }

    /// Lists all instances. Hidden folders (`.tmp-*`) are skipped; folders with a missing/invalid
    /// `instance.toml` become [`ListedInstance::Broken`].
    pub fn list(&self) -> Result<Vec<ListedInstance>> {
        let root = self.dirs.instances();
        if !root.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&root).map_err(io_err(&root))? {
            let entry = entry.map_err(io_err(&root))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let dir = entry.path();
            let item = match InstanceId::parse(&name) {
                None => ListedInstance::Broken {
                    error: InstanceError::InvalidPath(format!("folder name is not a valid id: {name}")),
                    dir,
                },
                Some(id) => match self.load(&id) {
                    Ok(inst) => ListedInstance::Ok(Box::new(inst)),
                    Err(error) => ListedInstance::Broken { dir, error },
                },
            };
            out.push(item);
        }
        out.sort_by(|a, b| match (a, b) {
            (ListedInstance::Ok(a), ListedInstance::Ok(b)) => {
                a.config.instance.name.to_lowercase().cmp(&b.config.instance.name.to_lowercase())
            }
            (ListedInstance::Ok(_), _) => std::cmp::Ordering::Less,
            (_, ListedInstance::Ok(_)) => std::cmp::Ordering::Greater,
            (ListedInstance::Broken { dir: a, .. }, ListedInstance::Broken { dir: b, .. }) => a.cmp(b),
        });
        Ok(out)
    }

    /// Loads `instance.toml`, applying schema migrations (backup `instance.toml.bak-v<N>`).
    pub fn load(&self, id: &InstanceId) -> Result<LoadedInstance> {
        let dir = self.instance_dir(id);
        let path = dir.join(INSTANCE_FILE);
        if !path.exists() {
            return Err(InstanceError::NotFound(id.to_string()));
        }
        let text = std::fs::read_to_string(&path).map_err(io_err(&path))?;
        let (config, read_only, migrated_from) = parse_config(&path, &text)?;
        if let Some(from) = migrated_from
            && !read_only
        {
            let bak = dir.join(format!("{INSTANCE_FILE}.bak-v{from}"));
            if !bak.exists() {
                hermes_store::write_atomic(&bak, text.as_bytes())?;
            }
            hermes_store::write_toml(&path, &config)?;
        }
        if config.instance.id != *id {
            return Err(InstanceError::InvalidConfig {
                path,
                message: format!("id \"{}\" differs from folder \"{id}\"", config.instance.id),
            });
        }
        Ok(LoadedInstance { id: id.clone(), dir, config, read_only, migrated_from })
    }

    /// Saves the configuration. Refuses files with a newer schema (read-only).
    pub fn save(&self, config: &InstanceConfig) -> Result<()> {
        let dir = self.instance_dir(&config.instance.id);
        let path = dir.join(INSTANCE_FILE);
        if path.exists() {
            let text = std::fs::read_to_string(&path).map_err(io_err(&path))?;
            if let Some(found) = schema_of(&text)
                && found > INSTANCE_SCHEMA_VERSION
            {
                return Err(InstanceError::SchemaTooNew { path, found, supported: INSTANCE_SCHEMA_VERSION });
            }
        } else if !dir.exists() {
            return Err(InstanceError::NotFound(config.instance.id.to_string()));
        }
        let mut cfg = config.clone();
        cfg.schema_version = INSTANCE_SCHEMA_VERSION;
        hermes_store::write_toml(&path, &cfg)?;
        Ok(())
    }

    fn name_taken(&self, name: &str, except: Option<&InstanceId>) -> Result<bool> {
        let lower = name.to_lowercase();
        Ok(self.list()?.iter().any(|i| match i {
            ListedInstance::Ok(inst) => Some(&inst.id) != except && inst.config.instance.name.to_lowercase() == lower,
            ListedInstance::Broken { .. } => false,
        }))
    }

    fn fresh_id(&self, name: &str) -> InstanceId {
        loop {
            let id = InstanceId::from_name(name, &random_suffix());
            let dir = self.instance_dir(&id);
            if !dir.exists() && !self.dirs.instances().join(format!(".tmp-{id}")).exists() {
                return id;
            }
        }
    }

    /// Creates the instance (folder, `.minecraft/` and `instance.toml`).
    pub fn create(&self, spec: NewInstance) -> Result<LoadedInstance> {
        let name = validate_name(&spec.name)?;
        if self.name_taken(&name, None)? {
            return Err(InstanceError::DuplicateName(name));
        }
        let id = self.fresh_id(&name);
        let config = InstanceConfig {
            schema_version: INSTANCE_SCHEMA_VERSION,
            instance: InstanceMeta {
                id: id.clone(),
                name,
                group: spec.group,
                icon: spec.icon,
                created: now_utc_secs(),
                notes: String::new(),
            },
            game: GameSpec { version: spec.game_version, version_sha1: None },
            loader: LoaderSpec { kind: spec.loader, version: spec.loader_version },
            java: JavaSettings::default(),
            window: WindowSettings::default(),
            launch: LaunchSettings::default(),
            source: spec.source,
            sandbox: SandboxSettings::default(),
            jar_mods: Vec::new(),
            bedrock: None,
        };
        let dir = self.instance_dir(&id);
        let game = dir.join(GAME_DIR);
        std::fs::create_dir_all(&game).map_err(io_err(&game))?;
        hermes_store::write_toml(&dir.join(INSTANCE_FILE), &config)?;
        Ok(LoadedInstance { id, dir, config, read_only: false, migrated_from: None })
    }

    /// Renames (display name; the id/folder is stable).
    pub fn rename(&self, id: &InstanceId, new_name: &str) -> Result<LoadedInstance> {
        let name = validate_name(new_name)?;
        if self.name_taken(&name, Some(id))? {
            return Err(InstanceError::DuplicateName(name));
        }
        let mut inst = self.writable(id)?;
        inst.config.instance.name = name;
        self.save(&inst.config)?;
        Ok(inst)
    }

    /// Changes the instance group (`None` = ungrouped).
    pub fn set_group(&self, id: &InstanceId, group: Option<GroupId>) -> Result<LoadedInstance> {
        let mut inst = self.writable(id)?;
        inst.config.instance.group = group;
        self.save(&inst.config)?;
        Ok(inst)
    }

    fn writable(&self, id: &InstanceId) -> Result<LoadedInstance> {
        let inst = self.load(id)?;
        if inst.read_only {
            return Err(InstanceError::SchemaTooNew {
                path: inst.dir.join(INSTANCE_FILE),
                found: inst.config.schema_version,
                supported: INSTANCE_SCHEMA_VERSION,
            });
        }
        Ok(inst)
    }

    /// Duplicates the instance. Immutable content (`mods/`, `resourcepacks/`, `shaderpacks/`) is
    /// hard-linked when possible; worlds and everything else are always copied.
    /// The copy is staged in `instances/.tmp-<id>` and renamed at the end (never half-done).
    pub fn duplicate(&self, id: &InstanceId, opts: &DuplicateOptions) -> Result<LoadedInstance> {
        let src = self.load(id)?;
        let name = validate_name(&opts.new_name)?;
        if self.name_taken(&name, None)? {
            return Err(InstanceError::DuplicateName(name));
        }
        let new_id = self.fresh_id(&name);
        let staging = self.dirs.instances().join(format!(".tmp-{new_id}"));
        let o = opts.clone();
        let decide = move |rel: &Path| -> CopyMode { duplicate_mode(rel, &o) };
        let result = (|| -> Result<LoadedInstance> {
            copy_tree(&src.dir, &staging, &decide)?;
            let mut cfg = src.config.clone();
            cfg.schema_version = INSTANCE_SCHEMA_VERSION;
            cfg.instance.id = new_id.clone();
            cfg.instance.name = name.clone();
            cfg.instance.group = opts.group.clone().or(cfg.instance.group);
            cfg.instance.created = now_utc_secs();
            std::fs::create_dir_all(staging.join(GAME_DIR)).map_err(io_err(&staging))?;
            hermes_store::write_toml(&staging.join(INSTANCE_FILE), &cfg)?;
            let dest = self.instance_dir(&new_id);
            std::fs::rename(&staging, &dest).map_err(io_err(&dest))?;
            Ok(LoadedInstance { id: new_id.clone(), dir: dest, config: cfg, read_only: false, migrated_from: None })
        })();
        if result.is_err() && staging.exists() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        result
    }

    /// Moves the whole instance into `<data>/trash/`. Refuses while running.
    pub fn delete(&self, id: &InstanceId) -> Result<PathBuf> {
        let dir = self.instance_dir(id);
        if !dir.exists() {
            return Err(InstanceError::NotFound(id.to_string()));
        }
        ensure_not_running(&dir)?;
        self.trash().put(&dir)
    }

    // ---------------------------------------------------------------- grupos

    fn groups_path(&self) -> PathBuf {
        self.dirs.root.join(GROUPS_FILE)
    }

    /// Reads `groups.toml` (missing = no groups), sorted by `order`.
    pub fn groups(&self) -> Result<Groups> {
        let path = self.groups_path();
        if !path.exists() {
            return Ok(Groups::default());
        }
        let mut g: Groups = hermes_store::read_toml(&path)?;
        g.normalize();
        Ok(g)
    }

    pub fn save_groups(&self, groups: &Groups) -> Result<()> {
        let mut g = groups.clone();
        g.schema_version = GROUPS_SCHEMA_VERSION;
        g.normalize();
        hermes_store::write_toml(&self.groups_path(), &g)?;
        Ok(())
    }

    /// Creates a group (at the end) and returns the generated id. Names are unique
    /// (case-insensitive) and at most [`GROUP_NAME_MAX`] characters.
    pub fn create_group(&self, name: &str) -> Result<GroupId> {
        let name = validate_group_name(name)?;
        let mut g = self.groups()?;
        if g.name_taken(&name, None) {
            return Err(InstanceError::DuplicateGroupName(name));
        }
        let base = InstanceId::from_name(&name, "g").as_str().trim_end_matches("-g").to_owned();
        let mut id = base.clone();
        let mut n = 2;
        while g.get(&GroupId(id.clone())).is_some() {
            id = format!("{base}-{n}");
            n += 1;
        }
        let order = g.groups.len() as u32;
        g.groups.push(Group { id: GroupId(id.clone()), name, collapsed: false, order });
        self.save_groups(&g)?;
        Ok(GroupId(id))
    }

    /// Renames a group (display name only; the id and the instances' references are stable).
    pub fn rename_group(&self, id: &GroupId, name: &str) -> Result<()> {
        let name = validate_group_name(name)?;
        let mut g = self.groups()?;
        if g.get(id).is_none() {
            return Err(InstanceError::GroupNotFound(id.0.clone()));
        }
        if g.name_taken(&name, Some(id)) {
            return Err(InstanceError::DuplicateGroupName(name));
        }
        if let Some(x) = g.get_mut(id) {
            x.name = name;
        }
        self.save_groups(&g)
    }

    pub fn set_group_collapsed(&self, id: &GroupId, collapsed: bool) -> Result<()> {
        let mut g = self.groups()?;
        g.get_mut(id).ok_or_else(|| InstanceError::GroupNotFound(id.0.clone()))?.collapsed = collapsed;
        self.save_groups(&g)
    }

    /// Reorders: `ids` in the new order; groups not listed go to the end in their previous order.
    pub fn reorder_groups(&self, ids: &[GroupId]) -> Result<()> {
        let mut g = self.groups()?;
        let mut sorted = Vec::with_capacity(g.groups.len());
        for id in ids {
            if let Some(pos) = g.groups.iter().position(|x| &x.id == id) {
                sorted.push(g.groups.remove(pos));
            }
        }
        sorted.append(&mut g.groups);
        g.groups = sorted;
        for (i, x) in g.groups.iter_mut().enumerate() {
            x.order = i as u32;
        }
        self.save_groups(&g)
    }

    /// Deletes the group; its instances become ungrouped (they are never deleted). Returns how many
    /// instances were ungrouped.
    ///
    /// All or nothing: every member's `instance.toml` is rewritten first and `groups.toml` last; if
    /// any write fails, the configs already rewritten are restored and the group is kept.
    /// Read-only instances (newer schema) keep the reference and show up as ungrouped, since the id
    /// no longer exists.
    pub fn delete_group(&self, id: &GroupId) -> Result<usize> {
        self.delete_group_with(id, |repo, groups| repo.save_groups(groups))
    }

    fn delete_group_with(&self, id: &GroupId, save_groups: impl FnOnce(&Self, &Groups) -> Result<()>) -> Result<usize> {
        let mut g = self.groups()?;
        let before = g.groups.len();
        g.groups.retain(|x| &x.id != id);
        if g.groups.len() == before {
            return Err(InstanceError::GroupNotFound(id.0.clone()));
        }
        let members: Vec<InstanceConfig> = self
            .list()?
            .into_iter()
            .filter_map(|item| match item {
                ListedInstance::Ok(inst) if inst.config.instance.group.as_ref() == Some(id) && !inst.read_only => {
                    Some(inst.config)
                }
                _ => None,
            })
            .collect();
        let mut written: Vec<&InstanceConfig> = Vec::with_capacity(members.len());
        let rollback = |written: &[&InstanceConfig]| {
            for original in written {
                if let Err(e) = self.save(original) {
                    tracing::warn!(instance = %original.instance.id, error = %e, "could not restore the group");
                }
            }
        };
        for original in &members {
            let mut cfg = original.clone();
            cfg.instance.group = None;
            if let Err(e) = self.save(&cfg) {
                rollback(&written);
                return Err(e);
            }
            written.push(original);
        }
        if let Err(e) = save_groups(self, &g) {
            rollback(&written);
            return Err(e);
        }
        Ok(members.len())
    }
}

fn duplicate_mode(rel: &Path, o: &DuplicateOptions) -> CopyMode {
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let Some(first) = parts.first() else { return CopyMode::Copy };
    if parts.len() == 1 {
        return match first.as_str() {
            crate::lock::LOCK_FILE | "natives" | "logs" | INSTANCE_FILE => CopyMode::Skip,
            PLAYTIME_FILE if !o.keep_playtime => CopyMode::Skip,
            _ => CopyMode::Copy,
        };
    }
    if first != GAME_DIR {
        return CopyMode::Copy;
    }
    let second = parts[1].as_str();
    let top_level = parts.len() == 2;
    match second {
        "saves" if !o.copy_worlds => CopyMode::Skip,
        "screenshots" if !o.copy_screenshots => CopyMode::Skip,
        "logs" | "crash-reports" if !o.copy_logs => CopyMode::Skip,
        s if top_level && s.starts_with("hs_err_pid") && !o.copy_logs => CopyMode::Skip,
        "servers.dat" | "servers.dat_old" if top_level && !o.copy_servers => CopyMode::Skip,
        "options.txt" | "optionsof.txt" | "optionsshaders.txt" if top_level && !o.copy_options => CopyMode::Skip,
        "mods" | "resourcepacks" | "shaderpacks" | "texturepacks" if !top_level => CopyMode::Link,
        _ => CopyMode::Copy,
    }
}

fn now_utc_secs() -> OffsetDateTime {
    let now = OffsetDateTime::now_utc();
    now.replace_nanosecond(0).unwrap_or(now)
}

/// Validates a display name (instance or group). Returns the trimmed name.
pub fn validate_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(InstanceError::InvalidName(NameProblem::Empty));
    }
    if name.chars().count() > 128 {
        return Err(InstanceError::InvalidName(NameProblem::TooLong));
    }
    if name.chars().any(char::is_control) {
        return Err(InstanceError::InvalidName(NameProblem::ControlChars));
    }
    Ok(name.to_owned())
}

/// Longest group name (characters). Shorter than instance names: it is a section header.
pub const GROUP_NAME_MAX: usize = 64;

/// Validates a group name: like [`validate_name`], at most [`GROUP_NAME_MAX`] characters.
pub fn validate_group_name(raw: &str) -> Result<String> {
    let name = validate_name(raw)?;
    if name.chars().count() > GROUP_NAME_MAX {
        return Err(InstanceError::GroupNameTooLong { max: GROUP_NAME_MAX });
    }
    Ok(name)
}

fn schema_of(text: &str) -> Option<u32> {
    let v: toml::Table = toml::from_str(text).ok()?;
    v.get("schema_version")?.as_integer().and_then(|n| u32::try_from(n).ok())
}

/// Parse + migration on `toml::Value` (not on the current structs, which change over time).
/// Returns `(config, read_only, migrated_from)`.
pub(crate) fn parse_config(path: &Path, text: &str) -> Result<(InstanceConfig, bool, Option<u32>)> {
    let invalid = |message: String| InstanceError::InvalidConfig { path: path.to_owned(), message };
    let mut table: toml::Table = toml::from_str(text).map_err(|e| invalid(e.to_string()))?;
    let found = match table.get("schema_version") {
        None => 0,
        Some(v) => v
            .as_integer()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| invalid("schema_version is not a valid integer".into()))?,
    };
    let read_only = found > INSTANCE_SCHEMA_VERSION;
    let mut migrated_from = None;
    if found < INSTANCE_SCHEMA_VERSION {
        migrate(&mut table, found).map_err(invalid)?;
        migrated_from = Some(found);
    }
    let config: InstanceConfig = table.try_into().map_err(|e: toml::de::Error| invalid(e.to_string()))?;
    Ok((config, read_only, migrated_from))
}

/// Migration chain `vN → vN+1`. Idempotent.
fn migrate(table: &mut toml::Table, from: u32) -> std::result::Result<(), String> {
    let mut v = from;
    while v < INSTANCE_SCHEMA_VERSION {
        match v {
            // v0: files without `schema_version` (pre-1.0 drafts). `last_played` and
            // `total_play_seconds` in [instance] moved to `playtime.toml`.
            0 => {
                if let Some(toml::Value::Table(inst)) = table.get_mut("instance") {
                    inst.remove("last_played");
                    inst.remove("total_play_seconds");
                    if let Some(toml::Value::String(icon)) = inst.get("icon")
                        && let Some(rest) = icon.strip_prefix("builtin:")
                    {
                        let key = format!("builtin/{rest}");
                        inst.insert("icon".into(), toml::Value::String(key));
                    }
                }
            }
            other => return Err(format!("unknown migration from version {other}")),
        }
        v += 1;
    }
    table.insert("schema_version".into(), toml::Value::Integer(i64::from(INSTANCE_SCHEMA_VERSION)));
    Ok(())
}

// -------------------------------------------------------------------- groups.toml

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub order: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Groups {
    pub schema_version: u32,
    #[serde(default, rename = "group")]
    pub groups: Vec<Group>,
}

impl Default for Groups {
    fn default() -> Self {
        Self { schema_version: GROUPS_SCHEMA_VERSION, groups: Vec::new() }
    }
}

impl Groups {
    pub fn get(&self, id: &GroupId) -> Option<&Group> {
        self.groups.iter().find(|g| &g.id == id)
    }
    pub fn get_mut(&mut self, id: &GroupId) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| &g.id == id)
    }
    /// `true` if another group (not `except`) already has this name, ignoring case and spaces
    /// around it.
    pub fn name_taken(&self, name: &str, except: Option<&GroupId>) -> bool {
        let wanted = name.trim().to_lowercase();
        self.groups.iter().any(|g| Some(&g.id) != except && g.name.trim().to_lowercase() == wanted)
    }
    fn normalize(&mut self) {
        self.groups.sort_by_key(|g| g.order);
        for (i, g) in self.groups.iter_mut().enumerate() {
            g.order = i as u32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> (tempfile::TempDir, InstanceRepo) {
        let d = tempfile::tempdir().unwrap();
        let dirs = DataDirs::at(d.path());
        dirs.ensure().unwrap();
        (d, InstanceRepo::new(dirs))
    }

    #[test]
    fn create_list_rename() {
        let (_d, r) = repo();
        let a = r.create(NewInstance::vanilla("Café World", "1.21.1")).unwrap();
        assert!(a.game_dir().is_dir());
        assert!(a.id.as_str().starts_with("cafe-world-"));
        assert!(matches!(r.create(NewInstance::vanilla("café world", "1.20.1")), Err(InstanceError::DuplicateName(_))));
        let b = r.create(NewInstance::vanilla("Other", "1.20.1")).unwrap();
        // broken instance
        let bad = r.dirs().instances().join("quebrada-0000");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join(INSTANCE_FILE), "this is not toml = = =").unwrap();
        let list = r.list().unwrap();
        assert_eq!(list.len(), 3);
        assert!(matches!(&list[2], ListedInstance::Broken { .. }));
        r.rename(&b.id, "Zeta").unwrap();
        assert_eq!(r.load(&b.id).unwrap().config.instance.name, "Zeta");
        assert!(matches!(r.rename(&b.id, "CAFÉ WORLD"), Err(InstanceError::DuplicateName(_))));
    }

    #[test]
    fn migration_and_newer_schema() {
        let (_d, r) = repo();
        let id = InstanceId::parse("legacy-0001").unwrap();
        let dir = r.instance_dir(&id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(INSTANCE_FILE),
            "[instance]\nid = \"legacy-0001\"\nname = \"Legacy\"\nicon = \"builtin:grass\"\ncreated = 2026-01-01T00:00:00Z\ntotal_play_seconds = 5\n[game]\nversion = \"1.12.2\"\n",
        )
        .unwrap();
        let inst = r.load(&id).unwrap();
        assert_eq!(inst.migrated_from, Some(0));
        assert_eq!(inst.config.instance.icon.as_deref(), Some("builtin/grass"));
        assert!(dir.join("instance.toml.bak-v0").exists());
        assert_eq!(r.load(&id).unwrap().migrated_from, None);

        let text = std::fs::read_to_string(dir.join(INSTANCE_FILE))
            .unwrap()
            .replace("schema_version = 1", "schema_version = 99");
        std::fs::write(dir.join(INSTANCE_FILE), text).unwrap();
        let inst = r.load(&id).unwrap();
        assert!(inst.read_only);
        assert!(matches!(r.save(&inst.config), Err(InstanceError::SchemaTooNew { .. })));
    }

    #[test]
    fn duplicate_respects_options() {
        let (_d, r) = repo();
        let a = r.create(NewInstance::vanilla("Base", "1.21.1")).unwrap();
        let g = a.game_dir();
        for f in ["mods/a.jar", "saves/w/level.dat", "options.txt", "servers.dat", "logs/latest.log", "config/x.toml"] {
            let p = g.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, f).unwrap();
        }
        std::fs::write(a.dir.join(PLAYTIME_FILE), "total_secs = 100\nsessions = 1\n").unwrap();
        let mut o = DuplicateOptions::new("Copy");
        o.copy_worlds = false;
        o.copy_servers = false;
        let b = r.duplicate(&a.id, &o).unwrap();
        let bg = b.game_dir();
        assert!(bg.join("mods/a.jar").exists());
        assert!(bg.join("config/x.toml").exists());
        assert!(bg.join("options.txt").exists());
        assert!(!bg.join("saves").exists());
        assert!(!bg.join("servers.dat").exists());
        assert!(!bg.join("logs").exists());
        assert!(!b.dir.join(PLAYTIME_FILE).exists());
        assert_eq!(r.load(&b.id).unwrap().config.instance.name, "Copy");
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn delete_goes_to_trash_and_respects_lock() {
        let (_d, r) = repo();
        let a = r.create(NewInstance::vanilla("Delete me", "1.21.1")).unwrap();
        let guard = crate::lock::InstanceLock::acquire(&a.dir).unwrap();
        assert!(matches!(r.delete(&a.id), Err(InstanceError::Running)));
        drop(guard);
        let dest = r.delete(&a.id).unwrap();
        assert!(dest.starts_with(r.dirs().root.join("trash")));
        assert!(!a.dir.exists());
    }

    #[test]
    fn groups_crud() {
        let (_d, r) = repo();
        let m = r.create_group("Modpacks").unwrap();
        let l = r.create_group("Old Versions").unwrap();
        assert_eq!(m.0, "modpacks");
        assert_eq!(l.0, "old-versions");
        // Names are unique (case-insensitive); ids stay unique when names slug the same.
        assert!(matches!(r.create_group("modpacks "), Err(InstanceError::DuplicateGroupName(_))));
        let dup = r.create_group("Modpacks!").unwrap();
        assert_eq!(dup.0, "modpacks-2");
        r.delete_group(&dup).unwrap();
        r.reorder_groups(std::slice::from_ref(&l)).unwrap();
        let g = r.groups().unwrap();
        assert_eq!(g.groups[0].id, l);
        assert_eq!(g.groups[1].id, m);
        r.set_group_collapsed(&m, true).unwrap();
        r.rename_group(&m, "Packs").unwrap();
        let mut spec = NewInstance::vanilla("Grouped", "1.21.1");
        spec.group = Some(m.clone());
        let inst = r.create(spec).unwrap();
        assert_eq!(r.delete_group(&m).unwrap(), 1);
        assert_eq!(r.load(&inst.id).unwrap().config.instance.group, None);
        assert!(r.groups().unwrap().get(&m).is_none());
        let text = std::fs::read_to_string(r.dirs().root.join(GROUPS_FILE)).unwrap();
        assert!(text.contains("[[group]]"));
    }

    #[test]
    fn rename_group_validates_names() {
        let (_d, r) = repo();
        let a = r.create_group("Tech").unwrap();
        r.create_group("Adventure").unwrap();
        r.rename_group(&a, "  Technology  ").unwrap();
        assert_eq!(r.groups().unwrap().get(&a).unwrap().name, "Technology");
        // Same name with another case is fine for the group itself, not for another group.
        r.rename_group(&a, "TECHNOLOGY").unwrap();
        assert!(matches!(r.rename_group(&a, "adventure"), Err(InstanceError::DuplicateGroupName(_))));
        assert!(matches!(r.rename_group(&a, "   "), Err(InstanceError::InvalidName(NameProblem::Empty))));
        let long = "x".repeat(GROUP_NAME_MAX + 1);
        assert!(matches!(r.rename_group(&a, &long), Err(InstanceError::GroupNameTooLong { .. })));
        r.rename_group(&a, &"y".repeat(GROUP_NAME_MAX)).unwrap();
        let ghost = GroupId("ghost".into());
        assert!(matches!(r.rename_group(&ghost, "Ghost"), Err(InstanceError::GroupNotFound(_))));
        assert!(matches!(r.create_group(&long), Err(InstanceError::GroupNameTooLong { .. })));
    }

    #[test]
    fn delete_group_ungroups_every_member_and_keeps_the_instances() {
        let (_d, r) = repo();
        let g = r.create_group("Packs").unwrap();
        let other = r.create_group("Other").unwrap();
        let mut ids = Vec::new();
        for name in ["One", "Two", "Three"] {
            let mut spec = NewInstance::vanilla(name, "1.21.1");
            spec.group = Some(g.clone());
            ids.push(r.create(spec).unwrap().id);
        }
        let mut spec = NewInstance::vanilla("Elsewhere", "1.21.1");
        spec.group = Some(other.clone());
        let elsewhere = r.create(spec).unwrap().id;
        assert_eq!(r.delete_group(&g).unwrap(), 3);
        for id in &ids {
            assert_eq!(r.load(id).unwrap().config.instance.group, None, "{id}");
        }
        assert_eq!(r.load(&elsewhere).unwrap().config.instance.group, Some(other));
        assert_eq!(r.list().unwrap().len(), 4, "no instance is deleted");
        assert!(r.groups().unwrap().get(&g).is_none());
        assert!(matches!(r.delete_group(&g), Err(InstanceError::GroupNotFound(_))));
    }

    #[test]
    fn delete_group_rolls_back_when_a_write_fails() {
        let (_d, r) = repo();
        let g = r.create_group("Packs").unwrap();
        let mut ids = Vec::new();
        for name in ["One", "Two"] {
            let mut spec = NewInstance::vanilla(name, "1.21.1");
            spec.group = Some(g.clone());
            ids.push(r.create(spec).unwrap().id);
        }
        let result = r.delete_group_with(&g, |_, _| Err(InstanceError::Timeout));
        assert!(matches!(result, Err(InstanceError::Timeout)));
        for id in &ids {
            assert_eq!(r.load(id).unwrap().config.instance.group.as_ref(), Some(&g), "{id} restored");
        }
        assert!(r.groups().unwrap().get(&g).is_some(), "the group is kept");
    }
}
