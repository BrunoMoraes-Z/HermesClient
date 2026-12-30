//! Instance list (Library): instances, groups and play time from `hermes-instance`.
//!
//! Loads run on tokio's blocking pool; every mutation (rename, move, duplicate, delete...) is a
//! blocking repo call followed by a reload. Errors go to the [`super::Toasts`] model.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::{App, Context, Task};
use hermes_core::{GroupId, InstanceConfig, InstanceId, Message, PlayTime};
use hermes_instance::repo::{DuplicateOptions, ListedInstance};
use hermes_instance::{InstanceError, InstanceRepo, playtime};
use hermes_theme::Rgba;
use time::OffsetDateTime;

use super::toasts::{ToastAction, ToastKind};
use super::{AppModels, Services, user_error};
use crate::model::{Group, InstanceArt, InstanceStatus, InstanceVm, LibrarySummary};

/// An instance folder whose `instance.toml` could not be read.
#[derive(Debug, Clone)]
pub struct BrokenInstance {
    pub dir: PathBuf,
    pub error: Message,
}

pub struct InstanceList {
    pub mock: bool,
    /// The first load finished.
    pub loaded: bool,
    pub groups: Vec<Group>,
    pub instances: Vec<InstanceVm>,
    pub broken: Vec<BrokenInstance>,
    pub summary: LibrarySummary,
    load_task: Option<Task<()>>,
    size_task: Option<Task<()>>,
}

struct Loaded {
    groups: Vec<Group>,
    instances: Vec<InstanceVm>,
    broken: Vec<BrokenInstance>,
}

impl InstanceList {
    pub fn new(mock: bool, _cx: &mut Context<Self>) -> Self {
        let mut list = Self {
            mock,
            loaded: false,
            groups: Vec::new(),
            instances: Vec::new(),
            broken: Vec::new(),
            summary: LibrarySummary::default(),
            load_task: None,
            size_task: None,
        };
        if mock {
            list.groups = crate::mock::groups();
            list.instances = crate::mock::instances();
            if std::env::var_os("HERMES_MOCK_BEDROCK").is_some() {
                list.groups.insert(1, Group { id: "bedrock".into(), name: "Bedrock".into(), collapsed: false });
                list.instances.extend(crate::mock::bedrock_instances());
            }
            list.summary = crate::mock::summary();
            list.loaded = true;
        }
        list
    }

    pub fn get(&self, id: &str) -> Option<&InstanceVm> {
        self.instances.iter().find(|i| i.id == id)
    }

    /// Total play time of every instance (seconds).
    pub fn total_play_secs(&self) -> u64 {
        self.instances.iter().map(|i| i.play_secs.unwrap_or(0)).sum()
    }

    /// Reloads instances and groups from disk (no-op in mock mode).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.mock {
            return;
        }
        let services = Services::get(cx);
        let repo = services.repo.clone();
        let icons = services.icons.clone();
        let task = crate::rt::spawn_blocking(cx, move || load_all(&repo, &icons));
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |list, cx| {
                match result {
                    Ok(Ok(loaded)) => {
                        list.groups = loaded.groups;
                        list.instances = loaded.instances;
                        list.broken = loaded.broken;
                    }
                    Ok(Err(e)) => {
                        tracing::warn!("could not list instances: {e}");
                        let err = user_error(&e);
                        AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                    }
                    Err(e) => tracing::warn!("instance listing task failed: {e}"),
                }
                list.loaded = true;
                list.load_task = None;
                list.measure_disk(cx);
                cx.notify();
            });
        }));
    }

    /// Measures the disk usage of the instances folder in the background.
    fn measure_disk(&mut self, cx: &mut Context<Self>) {
        let root = Services::get(cx).dirs.instances();
        let task = crate::rt::spawn_blocking(cx, move || dir_size(&root, 0));
        self.size_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(bytes) = task.await {
                let _ = this.update(cx, |list, cx| {
                    list.summary.disk_gb = Some(bytes as f64 / 1_073_741_824.0);
                    list.size_task = None;
                    cx.notify();
                });
            }
        }));
    }

    /// Runs a blocking repository mutation, then reloads. `done` runs on success (UI thread).
    pub fn mutate<R: Send + 'static>(
        &mut self,
        f: impl FnOnce(&InstanceRepo) -> Result<R, InstanceError> + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.mock {
            return;
        }
        let repo = Services::get(cx).repo.clone();
        let task = crate::rt::spawn_blocking(cx, move || f(&repo));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |list, cx| {
                match result {
                    Ok(Ok(r)) => done(list, r, cx),
                    Ok(Err(e)) => {
                        let err = user_error(&e);
                        AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                    }
                    Err(e) => tracing::warn!("instance task failed: {e}"),
                }
                list.refresh(cx);
            });
        })
        .detach();
    }

    pub fn rename(&mut self, id: &str, name: String, cx: &mut Context<Self>) {
        let Some(id) = InstanceId::parse(id) else { return };
        self.mutate(move |r| r.rename(&id, &name).map(|_| ()), |_, _, _| {}, cx);
    }

    /// Moves the instance to a group (`None` = ungrouped).
    pub fn set_group(&mut self, id: &str, group: Option<String>, cx: &mut Context<Self>) {
        let Some(iid) = InstanceId::parse(id) else { return };
        // Optimistic: drag and drop feels instant.
        if let Some(i) = self.instances.iter_mut().find(|i| i.id == id) {
            i.group = group.clone().unwrap_or_default();
            cx.notify();
        }
        self.mutate(move |r| r.set_group(&iid, group.map(GroupId)).map(|_| ()), |_, _, _| {}, cx);
    }

    /// Saves an edited `instance.toml`.
    pub fn save_config(&mut self, config: InstanceConfig, cx: &mut Context<Self>) {
        if let Some(i) = self.instances.iter_mut().find(|i| i.id == config.instance.id.as_str()) {
            i.config = Some(Arc::new(config.clone()));
        }
        self.mutate(move |r| r.save(&config), |_, _, _| {}, cx);
    }

    /// Edits the config of an instance in place and saves it.
    pub fn edit_config(&mut self, id: &str, f: impl FnOnce(&mut InstanceConfig), cx: &mut Context<Self>) {
        let Some(inst) = self.get(id) else { return };
        if inst.read_only {
            return;
        }
        let Some(cfg) = inst.config.as_deref() else { return };
        let mut cfg = cfg.clone();
        f(&mut cfg);
        self.save_config(cfg, cx);
    }

    pub fn duplicate(&mut self, id: &str, new_name: String, cx: &mut Context<Self>) {
        let Some(id) = InstanceId::parse(id) else { return };
        self.mutate(
            move |r| r.duplicate(&id, &DuplicateOptions::new(new_name)).map(|i| i.config.instance.name),
            |_, name, cx| {
                AppModels::get(cx).toasts.update(cx, |t, cx| {
                    t.push(ToastKind::Success, Message::new("toast-instance-duplicated").arg("name", name), None, cx)
                });
            },
            cx,
        );
    }

    /// Moves the instance to the trash and offers "Undo" for 10 s.
    pub fn delete(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(iid) = InstanceId::parse(id) else { return };
        let name = self.get(id).map(|i| i.name.clone()).unwrap_or_default();
        let dest = self.get(id).and_then(|i| i.dir.clone());
        self.instances.retain(|i| i.id != id);
        cx.notify();
        self.mutate(
            move |r| {
                let trash_path = r.delete(&iid)?;
                // The firewall's loopback exemption outlives the instance otherwise. Restoring
                // from the trash gets it back at the next launch (`Sandbox::spawn` syncs it).
                #[cfg(windows)]
                if let Err(e) = hermes_sandbox::set_loopback_exemption(&iid, false) {
                    tracing::warn!(instance = %iid, "could not remove the loopback exemption: {e}");
                }
                Ok(trash_path)
            },
            move |_, trash_path, cx| {
                let Some(dest) = dest else { return };
                let undo = ToastAction {
                    label: Message::new("action-undo"),
                    run: std::rc::Rc::new(move |cx: &mut App| restore_from_trash(trash_path.clone(), dest.clone(), cx)),
                };
                AppModels::get(cx).toasts.update(cx, |t, cx| {
                    t.push(ToastKind::Info, Message::new("toast-instance-deleted").arg("name", name), Some(undo), cx)
                });
            },
            cx,
        );
    }

    pub fn create_group(&mut self, name: String, then_move: Option<String>, cx: &mut Context<Self>) {
        if self.mock {
            // Mock mode: in memory only (screenshots).
            let id = hermes_core::InstanceId::from_name(&name, "g").as_str().trim_end_matches("-g").to_owned();
            let at = self.groups.iter().position(|g| g.id.is_empty()).unwrap_or(self.groups.len());
            self.groups.insert(at, Group { id: id.clone(), name, collapsed: false });
            if let Some(i) = then_move.and_then(|m| self.instances.iter_mut().find(|i| i.id == m)) {
                i.group = id;
            }
            cx.notify();
            return;
        }
        self.mutate(
            move |r| {
                let gid = r.create_group(&name)?;
                if let Some(id) = then_move.as_deref().and_then(InstanceId::parse) {
                    r.set_group(&id, Some(gid.clone()))?;
                }
                Ok(gid)
            },
            |_, _, _| {},
            cx,
        );
    }

    pub fn set_group_collapsed(&mut self, group: &str, collapsed: bool, cx: &mut Context<Self>) {
        if let Some(g) = self.groups.iter_mut().find(|g| g.id == group) {
            g.collapsed = collapsed;
            cx.notify();
        }
        if group.is_empty() {
            return; // the implicit "Ungrouped" section is not persisted
        }
        let gid = GroupId(group.to_owned());
        self.mutate(move |r| r.set_group_collapsed(&gid, collapsed), |_, _, _| {}, cx);
    }

    /// Renames a group (optimistic: the header changes at once; a failure reloads and toasts).
    pub fn rename_group(&mut self, group: &str, name: String, cx: &mut Context<Self>) {
        if group.is_empty() {
            return; // the implicit "Ungrouped" section has no name of its own
        }
        if let Some(g) = self.groups.iter_mut().find(|g| g.id == group) {
            g.name = name.trim().to_owned();
            cx.notify();
        }
        let gid = GroupId(group.to_owned());
        self.mutate(move |r| r.rename_group(&gid, &name), |_, _, _| {}, cx);
    }

    /// Deletes a group. Its instances are not deleted: they move to "Ungrouped" (optimistic), and
    /// a toast says how many moved.
    pub fn delete_group(&mut self, group: &str, cx: &mut Context<Self>) {
        if group.is_empty() {
            return;
        }
        let name = self.groups.iter().find(|g| g.id == group).map(|g| g.name.clone()).unwrap_or_default();
        let moved = ungroup_locally(&mut self.groups, &mut self.instances, group);
        cx.notify();
        let toast = move |count: usize, cx: &mut App| {
            AppModels::get(cx).toasts.update(cx, |t, cx| {
                let msg = Message::new("toast-group-deleted").arg("name", name.clone()).arg("count", count as u64);
                t.push(ToastKind::Success, msg, None, cx)
            });
        };
        if self.mock {
            toast(moved, cx);
            return;
        }
        let gid = GroupId(group.to_owned());
        self.mutate(move |r| r.delete_group(&gid), move |_, count, cx| toast(count, cx), cx);
    }
}

/// Removes `group` from the list and moves its instances to the implicit "Ungrouped" section
/// (added if missing). Returns how many instances moved.
fn ungroup_locally(groups: &mut Vec<Group>, instances: &mut [InstanceVm], group: &str) -> usize {
    groups.retain(|g| g.id != group);
    let mut moved = 0;
    for i in instances.iter_mut().filter(|i| i.group == group) {
        i.group.clear();
        moved += 1;
    }
    if instances.iter().any(|i| i.group.is_empty()) && !groups.iter().any(|g| g.id.is_empty()) {
        groups.push(Group { id: String::new(), name: String::new(), collapsed: false });
    }
    moved
}

/// Moves a deleted instance back from the trash (Undo).
fn restore_from_trash(from: PathBuf, to: PathBuf, cx: &mut App) {
    let task = crate::rt::spawn_blocking(cx, move || {
        if to.exists() {
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "destination exists"));
        }
        std::fs::rename(&from, &to)
    });
    let instances = AppModels::get(cx).instances;
    cx.spawn(async move |cx| {
        let result = task.await;
        if !matches!(result, Ok(Ok(()))) {
            tracing::warn!("could not restore the instance from the trash: {result:?}");
        }
        instances.update(cx, |list, cx| list.refresh(cx));
    })
    .detach();
}

/// Hermes 1.1.0 granted each game's AppContainer an ACE on the window station, which makes
/// Chromium-based apps (Edge, VS Code...) close at start-up while it exists. One left behind by
/// a crash or an update is removed once per run, the first time the instances are listed.
fn remove_legacy_window_station_grants(ids: &[InstanceId]) {
    #[cfg(windows)]
    {
        static DONE: std::sync::Once = std::sync::Once::new();
        DONE.call_once(|| match hermes_sandbox::remove_legacy_window_station_grants(ids) {
            Ok(true) => tracing::info!("removed legacy window-station ACEs of instance AppContainers"),
            Ok(false) => {}
            Err(e) => tracing::warn!("could not remove legacy window-station ACEs: {e}"),
        });
    }
    #[cfg(not(windows))]
    let _ = ids;
}

fn load_all(repo: &InstanceRepo, icons: &hermes_instance::IconLibrary) -> Result<Loaded, InstanceError> {
    let groups_file = repo.groups()?;
    let mut groups: Vec<Group> = groups_file
        .groups
        .iter()
        .map(|g| Group { id: g.id.0.clone(), name: g.name.clone(), collapsed: g.collapsed })
        .collect();
    let mut instances = Vec::new();
    let mut broken = Vec::new();
    let mut ids = Vec::new();
    // Installed Bedrock version, looked up once and only when an instance needs it.
    let mut bedrock: Option<Option<String>> = None;
    for item in repo.list()? {
        match item {
            ListedInstance::Ok(inst) => {
                ids.push(inst.config.instance.id.clone());
                let pt = playtime::load_playtime(&inst.dir);
                let version = if inst.config.bedrock.is_some() {
                    bedrock.get_or_insert_with(|| hermes_bedrock::detect().map(|i| i.version)).as_deref()
                } else {
                    None
                };
                let mut vm = to_vm(&inst.config, &inst.dir, inst.read_only, &pt, icons, version);
                if !groups.iter().any(|g| g.id == vm.group) {
                    vm.group = String::new();
                }
                instances.push(vm);
            }
            ListedInstance::Broken { dir, error } => {
                use hermes_core::Localize as _;
                broken.push(BrokenInstance { dir, error: error.message() });
            }
        }
    }
    remove_legacy_window_station_grants(&ids);
    if instances.iter().any(|i| i.group.is_empty()) {
        groups.push(Group { id: String::new(), name: String::new(), collapsed: false });
    }
    // Most recently played first inside each group.
    instances.sort_by(|a, b| b.last_played_ts.cmp(&a.last_played_ts).then_with(|| a.name.cmp(&b.name)));
    Ok(Loaded { groups, instances, broken })
}

/// Builds the view model of one instance.
pub fn to_vm(
    cfg: &InstanceConfig,
    dir: &Path,
    read_only: bool,
    pt: &PlayTime,
    icons: &hermes_instance::IconLibrary,
    bedrock_version: Option<&str>,
) -> InstanceVm {
    let id = cfg.instance.id.as_str().to_owned();
    let now = OffsetDateTime::now_utc();
    let last = pt.last_session.as_ref();
    let last_played_days = last.map(|s| (now - s.start).whole_days().max(0) as u32);
    let image = cfg.instance.icon.as_deref().filter(|k| icons.exists(k)).and_then(|k| icons.path_for(k).ok());
    let bedrock = cfg.bedrock.clone();
    let (java, mc_version) = if bedrock.is_some() {
        (0, bedrock_version.unwrap_or_default().to_owned())
    } else {
        let java = cfg.java.major.unwrap_or_else(|| super::java::guess_java_major(&cfg.game.version));
        (java, cfg.game.version.clone())
    };
    InstanceVm {
        name: cfg.instance.name.clone(),
        group: cfg.instance.group.as_ref().map(|g| g.0.clone()).unwrap_or_default(),
        loader: cfg.loader.kind,
        loader_version: cfg.loader.version.clone().unwrap_or_default(),
        mc_version,
        bedrock,
        java,
        art: art_for(&id, cfg.instance.icon.as_deref(), image),
        status: InstanceStatus::Idle,
        play_secs: (pt.sessions > 0).then_some(pt.total_secs),
        last_played_days,
        last_session_secs: last.map(|s| s.duration_secs).unwrap_or(0),
        sessions: pt.sessions,
        sandbox: cfg.sandbox.profile,
        sandbox_ok: true,
        dir: Some(dir.to_owned()),
        config: Some(Arc::new(cfg.clone())),
        read_only,
        last_played_ts: last.map(|s| s.start.unix_timestamp()),
        id,
    }
}

const GLYPHS: [IconName; 12] = [
    IconName::Box,
    IconName::Sparkles,
    IconName::Cog,
    IconName::Atom,
    IconName::Swords,
    IconName::Castle,
    IconName::TreePine,
    IconName::Gauge,
    IconName::Zap,
    IconName::Pickaxe,
    IconName::FlaskConical,
    IconName::Factory,
];

/// Icon art gradients (from, to), shared with the local server icons.
pub const GRADIENTS: [(u32, u32); 10] = [
    (0xF2B33D, 0xC97A1A),
    (0xE07B2E, 0xB4521A),
    (0x4A63E0, 0x2F3FB0),
    (0x6B7480, 0x454C56),
    (0x2FC2C8, 0x1A8E99),
    (0xD9473F, 0xA3261F),
    (0x8A4FD8, 0x5B2BA6),
    (0x3DBE7E, 0x23885A),
    (0x7DA35A, 0x527538),
    (0x5BA8E8, 0x2F6FB0),
];

/// Deterministic art: builtin icon names map to glyphs; anything else is derived from the id.
pub fn art_for(id: &str, icon_key: Option<&str>, image: Option<PathBuf>) -> InstanceArt {
    let h = id.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    let named = icon_key.and_then(|k| k.strip_prefix("builtin/")).and_then(|n| match n {
        "grass" | "forest" | "tree" => Some((IconName::TreePine, 7)),
        "stone" | "ore" | "pickaxe" => Some((IconName::Pickaxe, 3)),
        "tnt" => Some((IconName::Bomb, 5)),
        "gear" | "cog" => Some((IconName::Cog, 1)),
        "swords" => Some((IconName::Swords, 5)),
        "castle" => Some((IconName::Castle, 6)),
        _ => None,
    });
    let (glyph, grad) = named.unwrap_or((GLYPHS[(h as usize) % GLYPHS.len()], (h as usize / 7) % GRADIENTS.len()));
    let (from, to) = GRADIENTS[grad];
    InstanceArt { glyph, from: Rgba::hex(from), to: Rgba::hex(to), image }
}

/// Sum of file sizes under `dir` (bounded depth; symlinks are not followed).
fn dir_size(dir: &Path, depth: u32) -> u64 {
    if depth > 24 {
        return 0;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.filter_map(Result::ok)
        .map(|e| match e.file_type() {
            Ok(ft) if ft.is_dir() => dir_size(&e.path(), depth + 1),
            Ok(ft) if ft.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermes_instance::NewInstance;
    use hermes_store::DataDirs;

    #[test]
    fn loads_instances_and_ungrouped_section() {
        let d = tempfile::tempdir().unwrap();
        let dirs = DataDirs::at(d.path());
        dirs.ensure().unwrap();
        let repo = InstanceRepo::new(dirs.clone());
        let icons = hermes_instance::IconLibrary::for_data(&dirs);
        let g = repo.create_group("Tech").unwrap();
        let a = repo.create(NewInstance::vanilla("Alpha", "1.21.1")).unwrap();
        repo.create(NewInstance::vanilla("Beta", "1.20.1")).unwrap();
        repo.set_group(&a.id, Some(g.clone())).unwrap();
        let loaded = load_all(&repo, &icons).unwrap();
        assert_eq!(loaded.instances.len(), 2);
        assert_eq!(loaded.groups.len(), 2, "Tech + implicit ungrouped");
        assert!(loaded.groups.iter().any(|g| g.id.is_empty()));
        let alpha = loaded.instances.iter().find(|i| i.name == "Alpha").unwrap();
        assert_eq!(alpha.group, g.0);
        assert_eq!(alpha.play_secs, None);
        assert_eq!(alpha.java, 21);
        assert!(alpha.dir.as_ref().unwrap().is_dir());
    }

    #[test]
    fn deleting_a_group_moves_its_instances_to_ungrouped() {
        let mut groups = crate::mock::groups();
        let mut instances = crate::mock::instances();
        let tech = instances.iter().filter(|i| i.group == "tech").count();
        assert!(tech > 0);
        let total = instances.len();
        assert_eq!(ungroup_locally(&mut groups, &mut instances, "tech"), tech);
        assert_eq!(instances.len(), total, "instances are kept");
        assert!(instances.iter().all(|i| i.group != "tech"));
        assert!(!groups.iter().any(|g| g.id == "tech"));
        assert_eq!(groups.iter().filter(|g| g.id.is_empty()).count(), 1, "ungrouped section shown once");
        assert_eq!(ungroup_locally(&mut groups, &mut instances, "missing"), 0);
        assert_eq!(groups.iter().filter(|g| g.id.is_empty()).count(), 1);
    }

    #[test]
    fn art_is_deterministic() {
        let a = art_for("x-1", None, None);
        let b = art_for("x-1", None, None);
        assert_eq!(a.glyph, b.glyph);
        assert_eq!(art_for("y", Some("builtin/castle"), None).glyph, IconName::Castle);
    }
}
