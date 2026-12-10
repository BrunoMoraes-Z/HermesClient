//! Quick join: the servers (`servers.dat`) and singleplayer worlds of each instance, listed by the
//! split play buttons (library cards and rows, instance header) to start the game straight into
//! one of them.
//!
//! [`QuickJoinCache`] is a GPUI global filled lazily: the first render that needs an instance's
//! entries calls [`ensure`], which reads them on the blocking pool (`servers.dat` and every
//! `level.dat`, no folder sizes) and re-renders the caller when done. Entries are refreshed when a
//! game session of the instance exits ([`invalidate`]) and pushed directly by the Servers and
//! Worlds tabs when they load or change their lists ([`set_servers`], [`set_worlds`]).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui_kit::{App, Context, Global};
use hermes_instance::worlds::{self, WorldSummary};
use hermes_instance::{ServerList, WorldInfo};

use crate::model::InstanceVm;

/// Entries of each kind shown in a menu (the most recently played worlds, the first servers of
/// the list, like the game's own screen).
pub const MENU_LIMIT: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickServer {
    pub name: String,
    /// `host[:port]`.
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickWorld {
    /// Folder under `saves/` (what the game's quick play option takes).
    pub folder: String,
    pub name: String,
}

/// Servers and worlds of one instance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuickJoin {
    /// In `servers.dat` order.
    pub servers: Vec<QuickServer>,
    /// Most recently played first; damaged worlds left out.
    pub worlds: Vec<QuickWorld>,
}

impl QuickJoin {
    /// What a menu shows for an instance of `mc_version`: at most [`MENU_LIMIT`] servers and
    /// worlds; no worlds when the version cannot open one from the launcher
    /// ([`worlds::supports_quick_play_singleplayer`]).
    pub fn menu_items(&self, mc_version: &str) -> (&[QuickServer], &[QuickWorld]) {
        let servers = &self.servers[..self.servers.len().min(MENU_LIMIT)];
        let worlds = if worlds::supports_quick_play_singleplayer(mc_version) {
            &self.worlds[..self.worlds.len().min(MENU_LIMIT)]
        } else {
            &[]
        };
        (servers, worlds)
    }

    /// `true` when a menu for `mc_version` would list something.
    pub fn has_items(&self, mc_version: &str) -> bool {
        let (servers, worlds) = self.menu_items(mc_version);
        !servers.is_empty() || !worlds.is_empty()
    }
}

fn quick_worlds(list: &[WorldSummary]) -> Vec<QuickWorld> {
    list.iter().filter(|w| !w.damaged).map(|w| QuickWorld { folder: w.folder.clone(), name: w.name.clone() }).collect()
}

/// Reads the entries of a game directory (blocking). Unreadable files are an empty list: the
/// menu is a shortcut, the tabs report the errors.
pub fn load(game_dir: &Path) -> QuickJoin {
    let servers = match ServerList::load(game_dir) {
        Ok(list) => {
            list.servers.iter().map(|s| QuickServer { name: s.name().to_owned(), address: s.ip().to_owned() }).collect()
        }
        Err(e) => {
            tracing::debug!(dir = %game_dir.display(), error = %e, "quick join: servers.dat unreadable");
            Vec::new()
        }
    };
    let worlds = match worlds::list_world_summaries(game_dir) {
        Ok(list) => quick_worlds(&list),
        Err(e) => {
            tracing::debug!(dir = %game_dir.display(), error = %e, "quick join: saves unreadable");
            Vec::new()
        }
    };
    QuickJoin { servers, worlds }
}

#[derive(Default)]
struct Slot {
    data: Option<Arc<QuickJoin>>,
    loading: bool,
    /// Reload on the next [`ensure`] (the data, if any, is still shown meanwhile).
    stale: bool,
}

/// Per-instance quick join entries (GPUI global).
#[derive(Default)]
pub struct QuickJoinCache {
    slots: HashMap<String, Slot>,
}

impl Global for QuickJoinCache {}

/// The cached entries of an instance (no loading).
pub fn cached(instance_id: &str, cx: &App) -> Option<Arc<QuickJoin>> {
    cx.try_global::<QuickJoinCache>().and_then(|c| c.slots.get(instance_id)).and_then(|s| s.data.clone())
}

/// The cached entries of `inst`, starting a background load when there are none yet (or they
/// are stale). When the load finishes the calling view is notified. Never blocks.
pub fn ensure<T: 'static>(inst: &InstanceVm, cx: &mut Context<T>) -> Option<Arc<QuickJoin>> {
    let mock = crate::services::Services::get(cx).mock;
    let game = inst.game_dir();
    let cache = cx.default_global::<QuickJoinCache>();
    let slot = cache.slots.entry(inst.id.clone()).or_default();
    if slot.loading || (slot.data.is_some() && !slot.stale) {
        return slot.data.clone();
    }
    let Some(game) = game.filter(|_| !mock) else {
        // Mock instances (screenshots) and instances without a folder.
        let data = Arc::new(if mock { mock_entries(&inst.id) } else { QuickJoin::default() });
        slot.data = Some(data.clone());
        slot.stale = false;
        return Some(data);
    };
    slot.loading = true;
    slot.stale = false;
    let current = slot.data.clone();
    let id = inst.id.clone();
    let task = crate::rt::spawn_blocking(cx, move || load(&game));
    cx.spawn(async move |this, cx| {
        let data = task.await.unwrap_or_else(|e| {
            tracing::warn!("quick join task failed: {e}");
            QuickJoin::default()
        });
        cx.update(|cx| {
            let slot = cx.default_global::<QuickJoinCache>().slots.entry(id).or_default();
            slot.loading = false;
            slot.data = Some(Arc::new(data));
        });
        let _ = this.update(cx, |_, cx| cx.notify());
    })
    .detach();
    current
}

/// Reloads the entries of an instance on the next [`ensure`] (its game just exited: worlds were
/// played, servers added in game).
pub fn invalidate(instance_id: &str, cx: &mut App) {
    if let Some(slot) = cx.default_global::<QuickJoinCache>().slots.get_mut(instance_id) {
        slot.stale = true;
    }
}

fn update(instance_id: &str, cx: &mut App, f: impl FnOnce(&mut QuickJoin)) {
    let slot = cx.default_global::<QuickJoinCache>().slots.entry(instance_id.to_owned()).or_default();
    let mut data = slot.data.as_deref().cloned().unwrap_or_default();
    f(&mut data);
    slot.data = Some(Arc::new(data));
    if slot.loading {
        // A load started before this change may finish with older data: read again afterwards.
        slot.stale = true;
    }
}

/// The server list as the Servers tab loaded or saved it.
pub fn set_servers(instance_id: &str, servers: Vec<QuickServer>, cx: &mut App) {
    update(instance_id, cx, |d| d.servers = servers);
}

/// The worlds as the Worlds tab listed them (most recently played first).
pub fn set_worlds<'a>(instance_id: &str, list: impl IntoIterator<Item = &'a WorldInfo>, cx: &mut App) {
    let summaries: Vec<WorldSummary> = list.into_iter().map(WorldSummary::from).collect();
    let worlds = quick_worlds(&summaries);
    update(instance_id, cx, |d| d.worlds = worlds);
}

/// Mock entries (screenshots): servers and worlds for a few mock instances.
fn mock_entries(instance_id: &str) -> QuickJoin {
    let servers = || {
        crate::services::servers::mock()
            .into_iter()
            .map(|(s, _)| QuickServer { name: s.name, address: s.address })
            .collect::<Vec<_>>()
    };
    let world = |folder: &str, name: &str| QuickWorld { folder: folder.into(), name: name.into() };
    match instance_id {
        "cobblemon" => QuickJoin {
            servers: servers(),
            worlds: vec![
                world("Mega Base", "Mega Base"),
                world("Creative Lab", "Creative Lab"),
                world("Hardcore 2", "Hardcore #2"),
                world("SkyBlock", "SkyBlock Adventure"),
            ],
        },
        "vanilla" => QuickJoin {
            servers: Vec::new(),
            worlds: vec![world("New World", "New World"), world("Seed test", "Seed test 1.21.4")],
        },
        // 1.16.5: servers only (worlds cannot be opened from the launcher before 1.20).
        "create-ab" => {
            QuickJoin { servers: servers().into_iter().take(2).collect(), worlds: vec![world("Factory", "Factory")] }
        }
        _ => QuickJoin::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(servers: usize, worlds: usize) -> QuickJoin {
        QuickJoin {
            servers: (0..servers)
                .map(|i| QuickServer { name: format!("s{i}"), address: format!("s{i}.example") })
                .collect(),
            worlds: (0..worlds).map(|i| QuickWorld { folder: format!("w{i}"), name: format!("World {i}") }).collect(),
        }
    }

    #[test]
    fn menu_items_cap_and_hide_unsupported_worlds() {
        let e = entries(10, 9);
        let (s, w) = e.menu_items("1.21.1");
        assert_eq!((s.len(), w.len()), (MENU_LIMIT, MENU_LIMIT));
        assert_eq!(w[0].folder, "w0");
        let (s, w) = e.menu_items("1.12.2");
        assert_eq!((s.len(), w.len()), (MENU_LIMIT, 0));

        assert!(entries(0, 2).has_items("1.20.1"));
        assert!(!entries(0, 2).has_items("1.19.4"));
        assert!(entries(1, 0).has_items("1.7.10"));
        assert!(!QuickJoin::default().has_items("1.21.1"));
    }

    #[test]
    fn load_reads_servers_and_skips_damaged_worlds() {
        let d = tempfile::tempdir().unwrap();
        let game = d.path().join(".minecraft");
        std::fs::create_dir_all(game.join("saves/broken")).unwrap();
        std::fs::write(game.join("saves/broken/level.dat"), b"garbage").unwrap();
        let mut list = ServerList::load(&game).unwrap();
        list.add(hermes_instance::ServerEntry::new("A", "a.example:25566"));
        list.save(d.path(), &game).unwrap();
        let q = load(&game);
        assert_eq!(q.servers, [QuickServer { name: "A".into(), address: "a.example:25566".into() }]);
        assert!(q.worlds.is_empty());
        // Nothing there at all: empty, no error.
        assert_eq!(load(&d.path().join("missing")), QuickJoin::default());
    }
}
