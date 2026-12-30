//! Instance → Worlds tab (same visual language as the Servers tab): the worlds of
//! `.minecraft/saves` (name from `level.dat`, game mode, last played, size, `icon.png`) with
//! open folder, backup to zip (job), restore a backup, delete (trash with undo) and copy to
//! another instance; the selected world shows its data packs (enable/disable, add, remove).
//! Writes are refused while the game runs (`hermes_instance::worlds`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, Image, ImageFormat, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    img, point, px,
};
use hermes_core::Message;
use hermes_core::jobs::JobKind;
use hermes_instance::worlds::{self, BackupInfo, DataPack, GameMode, WorldInfo};

use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::model::InstanceVm;
use crate::services::datapacks::{self, LibraryPack};
use crate::services::toasts::ToastAction;
use crate::services::{AppModels, JobRequest, Services, ToastKind, user_error};
use crate::theme::colors;
use crate::ui::discover_view::WorldTarget;
use crate::ui::instance::running_lock_banner;
use crate::ui::kit::{Tone, banner, format_bytes, pill};
use crate::ui::library::last_played_text;
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, button, icon, icon_button};

const ROW_HEIGHT: f32 = 64.;
/// `icon.png` larger than this is not shown (untrusted file).
const MAX_ICON_BYTES: u64 = 512 * 1024;

/// A world plus its decoded icon.
#[derive(Clone)]
pub struct WorldVm {
    pub info: WorldInfo,
    pub icon: Option<Arc<Vec<u8>>>,
}

pub struct WorldsState {
    pub instance_id: String,
    pub worlds: Vec<WorldVm>,
    pub loaded: bool,
    /// Folder name of the selected world.
    pub selected: Option<String>,
    pub datapacks: Option<Vec<DataPack>>,
    pub backups: Vec<BackupInfo>,
    /// `ContentRevisions` revision last loaded (installs from Discover reload the lists).
    seen_rev: u64,
    /// "From library" panel: the instance's downloaded data packs, the packs and worlds ticked.
    pub library_open: bool,
    pub library: Option<Vec<LibraryPack>>,
    pub lib_packs: BTreeSet<String>,
    pub lib_worlds: BTreeSet<String>,
    tasks: Vec<Task<()>>,
}

impl WorldsState {
    fn new() -> Self {
        Self {
            instance_id: String::new(),
            worlds: Vec::new(),
            loaded: false,
            selected: None,
            datapacks: None,
            backups: Vec::new(),
            seen_rev: 0,
            library_open: false,
            library: None,
            lib_packs: BTreeSet::new(),
            lib_worlds: BTreeSet::new(),
            tasks: Vec::new(),
        }
    }

    /// Loads another instance, or reloads this one when its content revision moved (a data pack
    /// installed from Discover, a library pack added...).
    fn ensure(&mut self, inst: &InstanceVm, rev: u64, cx: &mut Context<Self>) {
        if self.instance_id == inst.id {
            if self.seen_rev != rev {
                self.seen_rev = rev;
                self.reload(inst, cx);
                if self.library_open {
                    self.load_library(inst, cx);
                }
            }
            return;
        }
        self.seen_rev = rev;
        self.instance_id = inst.id.clone();
        self.selected = None;
        self.datapacks = None;
        self.library_open = false;
        self.library = None;
        self.reload(inst, cx);
        // Screenshot helper (mock mode): `HERMES_START_DATAPACK_LIBRARY=1` opens "From library".
        if inst.dir.is_none() && std::env::var("HERMES_START_DATAPACK_LIBRARY").is_ok_and(|v| v == "1") {
            self.open_library(inst, cx);
        }
    }

    /// Opens the "From library" panel with the selected world ticked.
    pub fn open_library(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        self.library_open = true;
        self.lib_packs.clear();
        self.lib_worlds = self.selected.iter().cloned().collect();
        self.load_library(inst, cx);
        cx.notify();
    }

    fn load_library(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        let Some(dir) = inst.dir.clone() else {
            self.library = Some(mock_library());
            return;
        };
        let task = crate::rt::spawn_blocking(cx, move || datapacks::list_library(&dir));
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                s.library = Some(r.unwrap_or_default());
                cx.notify();
            });
        }));
    }

    /// Re-reads the worlds and the backups.
    pub fn reload(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        self.loaded = false;
        self.tasks.clear();
        let (Some(game), Some(dir)) = (inst.game_dir(), inst.dir.clone()) else {
            self.worlds = mock_worlds();
            self.backups = Vec::new();
            self.loaded = true;
            if self.selected.is_none() {
                self.selected = self.worlds.first().map(|w| w.info.folder.clone());
            }
            self.load_datapacks(cx);
            cx.notify();
            return;
        };
        let id = self.instance_id.clone();
        let task = crate::rt::spawn_blocking(cx, move || {
            let list = worlds::list_worlds(&game)?;
            let vms: Vec<WorldVm> = list
                .into_iter()
                .map(|info| {
                    let icon = info
                        .icon
                        .as_ref()
                        .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() <= MAX_ICON_BYTES))
                        .and_then(|p| std::fs::read(p).ok())
                        .filter(|b| b.starts_with(b"\x89PNG"))
                        .map(Arc::new);
                    WorldVm { info, icon }
                })
                .collect();
            let backups = worlds::list_backups(&worlds::backups_dir(&dir), None);
            Ok::<_, hermes_instance::InstanceError>((vms, backups))
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.instance_id != id {
                    return;
                }
                s.loaded = true;
                match r {
                    Ok(Ok((vms, backups))) => {
                        crate::services::quick_join::set_worlds(&id, vms.iter().map(|w| &w.info), cx);
                        s.worlds = vms;
                        s.backups = backups;
                        if s.selected.as_ref().is_none_or(|f| !s.worlds.iter().any(|w| &w.info.folder == f)) {
                            s.selected = s.worlds.first().map(|w| w.info.folder.clone());
                        }
                        s.load_datapacks(cx);
                    }
                    Ok(Err(e)) => {
                        let err = user_error(&e);
                        AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                    }
                    Err(e) => tracing::warn!("worlds task failed: {e}"),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn selected_world(&self) -> Option<&WorldVm> {
        let f = self.selected.as_ref()?;
        self.worlds.iter().find(|w| &w.info.folder == f)
    }

    fn select(&mut self, folder: String, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&folder) {
            return;
        }
        self.selected = Some(folder);
        self.load_datapacks(cx);
        cx.notify();
    }

    fn load_datapacks(&mut self, cx: &mut Context<Self>) {
        let Some(w) = self.selected_world() else {
            self.datapacks = None;
            return;
        };
        if Services::get(cx).mock {
            // Packs added this session first, so they show without scrolling.
            let mut list = Vec::new();
            let added = AppModels::get(cx).content.read(cx).mock_datapacks(&self.instance_id, &w.info.folder).to_vec();
            list.extend(added.into_iter().map(|(file, desc)| DataPack {
                id: format!("file/{file}"),
                is_zip: true,
                description: Some(desc),
                enabled: true,
                file_name: file,
            }));
            list.extend(mock_datapacks());
            self.datapacks = Some(list);
            return;
        }
        let path = w.info.path.clone();
        let folder = w.info.folder.clone();
        self.datapacks = None;
        let task = crate::rt::spawn_blocking(cx, move || worlds::list_datapacks(&path));
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.selected.as_ref() != Some(&folder) {
                    return;
                }
                s.datapacks = Some(match r {
                    Ok(Ok(v)) => v,
                    _ => Vec::new(),
                });
                cx.notify();
            });
        }));
    }

    /// Runs a blocking world operation, then reloads (and reports errors as toasts).
    fn run<T: Send + 'static>(
        &mut self,
        inst: &InstanceVm,
        op: impl FnOnce() -> hermes_instance::Result<T> + Send + 'static,
        done: impl FnOnce(T, &mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let task = crate::rt::spawn_blocking(cx, op);
        let inst = inst.clone();
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                match r {
                    Ok(Ok(v)) => done(v, s, cx),
                    Ok(Err(e)) => {
                        let err = user_error(&e);
                        AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                    }
                    Err(e) => tracing::warn!("world operation failed: {e}"),
                }
                s.reload(&inst, cx);
            });
        }));
    }
}

fn mock_worlds() -> Vec<WorldVm> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
    let w = |folder: &str, name: &str, mode: GameMode, hardcore: bool, days: i64, size: u64, version: &str| WorldVm {
        info: WorldInfo {
            folder: folder.into(),
            path: PathBuf::from(folder),
            name: name.into(),
            game_mode: Some(mode),
            hardcore,
            last_played_ms: Some(now - days * 86_400_000),
            version: Some(version.into()),
            size_bytes: size,
            icon: None,
            damaged: false,
        },
        icon: None,
    };
    vec![
        w("Mega Base", "Mega Base", GameMode::Survival, false, 0, 1_284_000_000, "1.21.1"),
        w("Creative Lab", "Creative Lab", GameMode::Creative, false, 3, 214_000_000, "1.21.1"),
        w("Hardcore 2", "Hardcore #2", GameMode::Survival, true, 21, 96_500_000, "1.20.1"),
        w("SkyBlock", "SkyBlock Adventure", GameMode::Adventure, false, 64, 18_200_000, "1.20.1"),
    ]
}

fn mock_library() -> Vec<LibraryPack> {
    let p = |file: &str, title: &str, size: u64| LibraryPack {
        file_name: file.into(),
        path: PathBuf::from(file),
        size,
        title: Some(title.into()),
    };
    vec![
        p("Terralith_1.21_v2.5.4.zip", "Terralith", 9_800_000),
        p("incendium_1.21_v5.4.zip", "Incendium", 6_400_000),
        p("BlazeandCave's Advancements Pack 1.19.zip", "BlazeandCave's Advancements Pack", 3_100_000),
    ]
}

fn mock_datapacks() -> Vec<DataPack> {
    let d = |name: &str, desc: &str, enabled: bool| DataPack {
        file_name: name.into(),
        id: format!("file/{name}"),
        is_zip: name.ends_with(".zip"),
        description: Some(desc.into()),
        enabled,
    };
    vec![
        d("Terralith_1.21_v2.5.4.zip", "Explore almost 100 new biomes", true),
        d("vanilla-tweaks-crafting.zip", "Vanilla Tweaks crafting recipes", true),
        d("coordinates-hud", "Shows coordinates on the action bar", false),
    ]
}

fn mode_label(w: &WorldInfo, cx: &App) -> SharedString {
    if w.hardcore {
        return t(cx, "worlds-mode-hardcore");
    }
    match w.game_mode {
        Some(GameMode::Survival) => t(cx, "worlds-mode-survival"),
        Some(GameMode::Creative) => t(cx, "worlds-mode-creative"),
        Some(GameMode::Adventure) => t(cx, "worlds-mode-adventure"),
        Some(GameMode::Spectator) => t(cx, "worlds-mode-spectator"),
        None => t(cx, "worlds-mode-unknown"),
    }
}

fn last_played(ms: Option<i64>, cx: &App) -> SharedString {
    let days = ms.map(|ms| {
        let now = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
        u32::try_from(((now - ms).max(0)) / 86_400_000).unwrap_or(u32::MAX)
    });
    last_played_text(days, cx)
}

fn world_icon(bytes: Option<&Arc<Vec<u8>>>, size: f32, cx: &App) -> AnyElement {
    let c = colors(cx);
    match bytes {
        Some(b) => div()
            .flex_none()
            .size(px(size))
            .rounded(px(8.))
            .overflow_hidden()
            .child(img(Arc::new(Image::from_bytes(ImageFormat::Png, b.as_ref().clone()))).size(px(size)))
            .into_any_element(),
        None => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded(px(8.))
            .bg(c.surface3)
            .child(icon(IconName::Globe, size * 0.5, c.muted))
            .into_any_element(),
    }
}

/// Backup job (zip into `<instance>/.hermes/backups/`).
fn backup_job(inst: &InstanceVm, world: &WorldInfo, st: Entity<WorldsState>, cx: &mut App) {
    let Some(dir) = inst.dir.clone() else { return };
    let path = world.path.clone();
    let title = Message::new("worlds-job-backup").arg("name", world.name.clone());
    let inst2 = inst.clone();
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::Refresh, title).instance(inst.id.clone()),
            move |ctx| {
                let (path, dir) = (path.clone(), dir.clone());
                async move {
                    let sink = ctx.sink();
                    let cancel = ctx.cancel.clone();
                    tokio::task::spawn_blocking(move || {
                        worlds::backup_world(
                            &path,
                            &worlds::backups_dir(&dir),
                            worlds::DEFAULT_BACKUPS_KEPT,
                            &|done, total| sink.bytes(done, Some(total)),
                            &|| !cancel.is_cancelled(),
                        )
                    })
                    .await
                    .map_err(crate::services::errors::internal_error)?
                    .map_err(|e| user_error(&e))
                }
            },
            move |zip: PathBuf, cx| {
                let name = zip.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                AppModels::get(cx).toasts.update(cx, |t, cx| {
                    t.push(ToastKind::Success, Message::new("worlds-backup-done").arg("file", name), None, cx)
                });
                st.update(cx, |s, cx| s.reload(&inst2, cx));
            },
            cx,
        );
    });
}

/// Restores a backup zip as a new world (job).
fn restore_job(inst: &InstanceVm, zip: PathBuf, st: Entity<WorldsState>, cx: &mut App) {
    let Some(game) = inst.game_dir() else { return };
    let file = zip.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let title = Message::new("worlds-job-restore").arg("file", file);
    let inst2 = inst.clone();
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::Refresh, title).instance(inst.id.clone()),
            move |_ctx| {
                let (zip, saves) = (zip.clone(), game.join(worlds::SAVES_DIR));
                async move {
                    tokio::task::spawn_blocking(move || worlds::restore_backup(&zip, &saves))
                        .await
                        .map_err(crate::services::errors::internal_error)?
                        .map_err(|e| user_error(&e))
                }
            },
            move |dest: PathBuf, cx| {
                let folder = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                AppModels::get(cx).toasts.update(cx, |t, cx| {
                    t.push(
                        ToastKind::Success,
                        Message::new("worlds-restore-done").arg("name", folder.clone()),
                        None,
                        cx,
                    )
                });
                st.update(cx, |s, cx| {
                    s.selected = Some(folder);
                    s.reload(&inst2, cx)
                });
            },
            cx,
        );
    });
}

/// Copies a world into another instance (job).
fn copy_job(world: &WorldInfo, target: &InstanceVm, cx: &mut App) {
    let Some(game) = target.game_dir() else { return };
    let path = world.path.clone();
    let title = Message::new("worlds-job-copy").arg("name", world.name.clone()).arg("instance", target.name.clone());
    let target_name = target.name.clone();
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::Refresh, title).instance(target.id.clone()),
            move |_ctx| {
                let (path, saves) = (path.clone(), game.join(worlds::SAVES_DIR));
                async move {
                    tokio::task::spawn_blocking(move || worlds::copy_world(&path, &saves))
                        .await
                        .map_err(crate::services::errors::internal_error)?
                        .map_err(|e| user_error(&e))
                }
            },
            move |_dest: PathBuf, cx| {
                AppModels::get(cx).toasts.update(cx, |t, cx| {
                    t.push(
                        ToastKind::Success,
                        Message::new("worlds-copy-done").arg("instance", target_name.clone()),
                        None,
                        cx,
                    )
                });
            },
            cx,
        );
    });
}

/// Moves a world to the trash, with "Undo".
fn delete_world(inst: &InstanceVm, world: &WorldInfo, st: &Entity<WorldsState>, cx: &mut App) {
    let trash = Services::get(cx).repo.trash();
    let (path, name) = (world.path.clone(), world.name.clone());
    let inst2 = inst.clone();
    let st2 = st.clone();
    st.update(cx, |s, cx| {
        let trash2 = trash.clone();
        let original = path.clone();
        s.run(
            inst,
            move || worlds::trash_world(&path, &trash2),
            move |trashed: PathBuf, _, cx| {
                let undo = ToastAction {
                    label: Message::new("action-undo"),
                    run: std::rc::Rc::new(move |cx: &mut App| {
                        let (trash, trashed, original) = (trash.clone(), trashed.clone(), original.clone());
                        let inst3 = inst2.clone();
                        st2.update(cx, |s, cx| {
                            s.run(&inst3, move || trash.restore(&trashed, &original), |_, _, _| {}, cx)
                        });
                    }),
                };
                AppModels::get(cx).toasts.update(cx, |t, cx| {
                    t.push(ToastKind::Info, Message::new("worlds-deleted").arg("name", name), Some(undo), cx)
                });
            },
            cx,
        );
    });
}

impl HermesApp {
    pub fn render_worlds_tab(&mut self, inst: &InstanceVm, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let st = self.screen::<WorldsState>(cx, |cx| cx.new(|_| WorldsState::new()));
        let rev = AppModels::get(cx).content.read(cx).revision(&inst.id);
        st.update(cx, |s, cx| s.ensure(inst, rev, cx));
        let locked = AppModels::get(cx).sessions.read(cx).is_running(&inst.id) || inst.read_only;
        let busy = AppModels::get(cx).jobs.read(cx).is_locked(&inst.id);
        let (vms, loaded, selected, backups) = {
            let s = st.read(cx);
            (s.worlds.clone(), s.loaded, s.selected.clone(), s.backups.clone())
        };
        let total: u64 = vms.iter().map(|w| w.info.size_bytes).sum();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, w) in vms.iter().enumerate() {
            rows.push(self.render_world_row(
                inst,
                &st,
                i,
                w,
                selected.as_deref() == Some(w.info.folder.as_str()),
                locked || busy,
                cx,
            ));
        }
        if loaded && vms.is_empty() {
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .py(px(40.))
                    .child(icon(IconName::Globe, 28., c.muted))
                    .child(div().text_color(c.muted).child(t(cx, "worlds-empty")))
                    .into_any_element(),
            );
        }
        let st_refresh = st.clone();
        let inst_refresh = inst.clone();
        let saves = inst.game_dir().map(|g| g.join(worlds::SAVES_DIR));
        let st_restore = st.clone();
        let inst_restore = inst.clone();
        let restore_title = t(cx, "worlds-restore-dialog").to_string();
        let zip_filter = t(cx, "worlds-zip-filter").to_string();
        let backups_for_menu = backups.clone();
        let list = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "worlds-title")))
                    .child(div().text_size(px(12.)).text_color(c.subtle).child(ta(
                        cx,
                        "worlds-summary",
                        crate::args![("count", vms.len() as i64), ("size", format_bytes(total, cx))],
                    )))
                    .child(div().flex_1())
                    .child(
                        button(
                            "worlds-refresh",
                            ButtonKind::Ghost,
                            Some(IconName::RefreshCw),
                            t(cx, "worlds-refresh"),
                            false,
                            cx,
                        )
                        .on_click(move |_, _, cx| st_refresh.update(cx, |s, cx| s.reload(&inst_refresh, cx))),
                    )
                    .child(
                        button(
                            "worlds-open-saves",
                            ButtonKind::Ghost,
                            Some(IconName::FolderOpen),
                            t(cx, "worlds-open-saves"),
                            false,
                            cx,
                        )
                        .on_click(move |_, _, cx| {
                            if let Some(s) = &saves {
                                let _ = std::fs::create_dir_all(s);
                                cx.open_with_system(s);
                            }
                        }),
                    )
                    .child(
                        button(
                            "worlds-restore",
                            ButtonKind::Secondary,
                            Some(IconName::ArchiveRestore),
                            t(cx, "worlds-restore"),
                            false,
                            cx,
                        )
                        .when(locked || busy, |b| b.opacity(0.5).cursor_default())
                        .when(!(locked || busy), |b| {
                            b.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    let mut entries: Vec<MenuEntry> = Vec::new();
                                    if !backups_for_menu.is_empty() {
                                        entries.push(MenuEntry::Header(t(cx, "worlds-restore-recent")));
                                        for b in backups_for_menu.iter().take(10) {
                                            let (zip, st, inst) =
                                                (b.path.clone(), st_restore.clone(), inst_restore.clone());
                                            let label = backup_label(b, cx);
                                            entries.push(MenuEntry::item(IconName::Archive, label, move |_, _, cx| {
                                                restore_job(&inst, zip.clone(), st.clone(), cx)
                                            }));
                                        }
                                        entries.push(MenuEntry::Separator);
                                    }
                                    let (st, inst, title, filter) = (
                                        st_restore.clone(),
                                        inst_restore.clone(),
                                        restore_title.clone(),
                                        zip_filter.clone(),
                                    );
                                    let start = inst.dir.as_ref().map(|d| worlds::backups_dir(d));
                                    entries.push(MenuEntry::item(
                                        IconName::FileArchive,
                                        t(cx, "worlds-restore-file"),
                                        move |_, _, cx| {
                                            let (st, inst, title, filter, start) = (
                                                st.clone(),
                                                inst.clone(),
                                                title.clone(),
                                                filter.clone(),
                                                start.clone(),
                                            );
                                            cx.spawn(async move |_, cx| {
                                                let mut dlg = rfd::AsyncFileDialog::new()
                                                    .set_title(title)
                                                    .add_filter(filter, &["zip"]);
                                                if let Some(s) = start.filter(|s| s.is_dir()) {
                                                    dlg = dlg.set_directory(s);
                                                }
                                                let Some(f) = dlg.pick_file().await else { return };
                                                let p = f.path().to_path_buf();
                                                cx.update(|cx| restore_job(&inst, p, st, cx));
                                            })
                                            .detach();
                                        },
                                    ));
                                    this.open_menu(
                                        point(ev.position.x - px(200.), ev.position.y + px(16.)),
                                        entries,
                                        cx,
                                    );
                                }),
                            )
                        }),
                    ),
            )
            .children(rows);
        let detail = selected
            .and_then(|f| vms.iter().find(|w| w.info.folder == f).cloned())
            .map(|w| self.render_world_detail(inst, &st, &w, &backups, locked || busy, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .px(px(28.))
            .py(px(18.))
            .when_some(running_lock_banner(&inst.id, cx), |d, b| d.child(b))
            .child(div().flex().items_start().gap(px(16.)).child(list).when_some(detail, |d, e| d.child(e)))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_world_row(
        &self,
        inst: &InstanceVm,
        st: &Entity<WorldsState>,
        i: usize,
        w: &WorldVm,
        selected: bool,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let info = &w.info;
        let st_sel = st.clone();
        let folder = info.folder.clone();
        let (mode_fg, mode_bg) = if info.hardcore {
            (c.danger, c.danger_soft)
        } else if info.game_mode == Some(GameMode::Creative) {
            (c.accent, c.accent_soft)
        } else {
            (c.muted, c.surface2)
        };
        let inst_menu = inst.clone();
        let w_menu = info.clone();
        let st_menu = st.clone();
        let path = info.path.clone();
        div()
            .id(("world-row", i))
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(ROW_HEIGHT))
            .px(px(12.))
            .rounded(px(10.))
            .bg(if selected { c.accent_soft } else { c.surface })
            .border_1()
            .border_color(if selected { c.accent } else { c.border })
            .cursor_pointer()
            .on_click(move |_, _, cx| st_sel.update(cx, |s, cx| s.select(folder.clone(), cx)))
            .child(world_icon(w.icon.as_ref(), 40., cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(info.name.clone()))
                            .when(info.name != info.folder, |d| {
                                d.child(
                                    div().truncate().text_size(px(12.)).text_color(c.subtle).child(info.folder.clone()),
                                )
                            })
                            .when(info.damaged, |d| d.child(pill(t(cx, "worlds-damaged"), c.warning, c.warning_soft))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child(pill(mode_label(info, cx), mode_fg, mode_bg))
                            .when_some(info.version.clone(), |d, v| d.child(pill(v, c.muted, c.surface2))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(2.))
                    .w(px(130.))
                    .text_size(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(c.muted)
                            .child(icon(IconName::Clock, 12., c.muted))
                            .child(last_played(info.last_played_ms, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(c.subtle)
                            .child(icon(IconName::HardDrive, 12., c.subtle))
                            .child(format_bytes(info.size_bytes, cx)),
                    ),
            )
            .child(
                icon_button(("world-folder", i), IconName::FolderOpen, 30., false, cx)
                    .tooltip({
                        let tip = t(cx, "action-open-folder");
                        move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    })
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        if path.is_dir() {
                            cx.open_with_system(&path);
                        }
                    }),
            )
            .child(icon_button(("world-more", i), IconName::Ellipsis, 30., false, cx).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let entries = world_menu(&inst_menu, &w_menu, &st_menu, locked, cx);
                    this.open_menu(point(ev.position.x - px(210.), ev.position.y + px(16.)), entries, cx);
                }),
            ))
            .into_any_element()
    }

    fn render_world_detail(
        &self,
        inst: &InstanceVm,
        st: &Entity<WorldsState>,
        w: &WorldVm,
        backups: &[BackupInfo],
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let info = w.info.clone();
        let packs = st.read(cx).datapacks.clone();
        let label = |text: SharedString| div().text_size(px(12.)).text_color(c.muted).child(text);
        let fact = |k: SharedString, v: SharedString| {
            div()
                .flex()
                .justify_between()
                .gap(px(8.))
                .text_size(px(12.))
                .child(div().text_color(c.muted).child(k))
                .child(div().truncate().child(v))
        };
        let world_backups: Vec<BackupInfo> =
            backups.iter().filter(|b| b.world_folder == info.folder).cloned().collect();
        let last_backup: SharedString =
            world_backups.first().map(|b| backup_label(b, cx)).unwrap_or_else(|| t(cx, "worlds-backup-none"));
        let pack_rows: Vec<AnyElement> = match &packs {
            None => {
                vec![div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "discover-loading")).into_any_element()]
            }
            Some(list) if list.is_empty() => vec![
                div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "worlds-datapacks-empty")).into_any_element(),
            ],
            Some(list) => list
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let (st_t, inst_t, path_t, name_t) =
                        (st.clone(), inst.clone(), info.path.clone(), p.file_name.clone());
                    let (st_r, inst_r, path_r, name_r) =
                        (st.clone(), inst.clone(), info.path.clone(), p.file_name.clone());
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(c.border)
                        .child(icon(if p.is_zip { IconName::FileArchive } else { IconName::Folder }, 14., c.muted))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(p.file_name.clone()))
                                .when_some(p.description.clone(), |d, desc| {
                                    d.child(div().truncate().text_size(px(11.)).text_color(c.subtle).child(desc))
                                }),
                        )
                        .child(toggle_switch(("datapack-toggle", i)).checked(p.enabled).disabled(locked).on_click(
                            move |on, _, cx| {
                                let on = *on;
                                if Services::get(cx).mock {
                                    return;
                                }
                                let (path, name) = (path_t.clone(), name_t.clone());
                                st_t.update(cx, |s, cx| {
                                    s.run(
                                        &inst_t,
                                        move || worlds::set_datapack_enabled(&path, &name, on),
                                        |_, _, _| {},
                                        cx,
                                    )
                                });
                            },
                        ))
                        .child(
                            icon_button(("datapack-remove", i), IconName::Trash, 26., false, cx)
                                .when(locked, |b| b.opacity(0.4))
                                .tooltip({
                                    let tip = t(cx, "worlds-datapack-remove");
                                    move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                })
                                .on_click(move |_, _, cx| {
                                    if locked || Services::get(cx).mock {
                                        return;
                                    }
                                    let trash = Services::get(cx).repo.trash();
                                    let (path, name) = (path_r.clone(), name_r.clone());
                                    let shown = name.clone();
                                    st_r.update(cx, |s, cx| {
                                        s.run(
                                            &inst_r,
                                            move || worlds::remove_datapack(&path, &name, &trash),
                                            move |_, _, cx| {
                                                AppModels::get(cx).toasts.update(cx, |t, cx| {
                                                    t.push(
                                                        ToastKind::Info,
                                                        Message::new("worlds-datapack-removed").arg("name", shown),
                                                        None,
                                                        cx,
                                                    )
                                                });
                                            },
                                            cx,
                                        )
                                    });
                                }),
                        )
                        .into_any_element()
                })
                .collect(),
        };
        let (st_add, inst_add, path_add) = (st.clone(), inst.clone(), info.path.clone());
        let world_add = WorldTarget { folder: info.folder.clone(), name: info.name.clone() };
        let library = self.render_datapack_library(inst, st, locked, cx);
        let st_backup = st.clone();
        let (inst_backup, info_backup) = (inst.clone(), info.clone());
        let mode = mode_label(&info, cx);
        let played = last_played(info.last_played_ms, cx);
        let size = format_bytes(info.size_bytes, cx);
        div()
            .id("world-detail")
            .flex()
            .flex_col()
            .gap(px(10.))
            .w(px(340.))
            .flex_none()
            .p(px(16.))
            .rounded(px(12.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .child(
                div().flex().items_center().gap(px(12.)).child(world_icon(w.icon.as_ref(), 48., cx)).child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(info.name.clone()),
                        )
                        .child(div().truncate().text_size(px(12.)).text_color(c.muted).child(info.folder.clone())),
                ),
            )
            .child(fact(t(cx, "worlds-field-mode"), mode))
            .child(fact(
                t(cx, "worlds-field-version"),
                info.version.clone().map(Into::into).unwrap_or_else(|| "—".into()),
            ))
            .child(fact(t(cx, "worlds-field-played"), played))
            .child(fact(t(cx, "worlds-field-size"), size.into()))
            .child(fact(t(cx, "worlds-field-backup"), last_backup))
            .child(
                div().flex().gap(px(8.)).pt(px(4.)).child(
                    button(
                        "world-backup",
                        ButtonKind::Primary,
                        Some(IconName::Archive),
                        t(cx, "worlds-backup"),
                        false,
                        cx,
                    )
                    .when(locked, |b| b.opacity(0.5).cursor_default())
                    .when(!locked, |b| {
                        b.on_click(move |_, _, cx| backup_job(&inst_backup, &info_backup, st_backup.clone(), cx))
                    }),
                ),
            )
            .when(locked, |d| d.child(banner(Tone::Warning, t(cx, "worlds-locked"), None, &c)))
            .child(div().h(px(6.)))
            .child(
                div().flex().items_center().child(div().flex_1().child(label(t(cx, "worlds-datapacks")))).child(
                    button(
                        "datapack-add",
                        ButtonKind::Ghost,
                        Some(IconName::Plus),
                        t(cx, "worlds-datapack-add"),
                        true,
                        cx,
                    )
                    .when(locked, |b| b.opacity(0.5).cursor_default())
                    .when(!locked, |b| {
                        b.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let entries = datapack_add_menu(&st_add, &inst_add, &path_add, &world_add, cx);
                                this.open_menu(point(ev.position.x - px(200.), ev.position.y + px(16.)), entries, cx);
                            }),
                        )
                    }),
                ),
            )
            .when_some(library, |d, l| d.child(l))
            .children(pack_rows)
            .child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "worlds-datapacks-hint")))
            .into_any_element()
    }
}

/// "Add" menu of a world's data packs: from disk, from the instance's library, or Discover.
fn datapack_add_menu(
    st: &Entity<WorldsState>,
    inst: &InstanceVm,
    world_path: &Path,
    world: &WorldTarget,
    cx: &App,
) -> Vec<MenuEntry> {
    let (st1, inst1, path1) = (st.clone(), inst.clone(), world_path.to_path_buf());
    let (st2, inst2) = (st.clone(), inst.clone());
    let (id3, world3) = (inst.id.clone(), world.clone());
    vec![
        MenuEntry::item(IconName::HardDrive, t(cx, "worlds-datapack-from-disk"), move |_, _, cx| {
            add_from_disk(&st1, &inst1, &path1, cx)
        }),
        MenuEntry::item(IconName::Library, t(cx, "worlds-datapack-from-library"), move |_, _, cx| {
            st2.update(cx, |s, cx| s.open_library(&inst2, cx))
        }),
        MenuEntry::item(IconName::Search, t(cx, "worlds-datapack-browse"), move |app, _, cx| {
            crate::ui::discover::open_for_world(app, &id3, world3.clone(), cx)
        }),
    ]
}

/// "From disk…": native picker (zips), copied into the world.
fn add_from_disk(st: &Entity<WorldsState>, inst: &InstanceVm, world_path: &Path, cx: &mut App) {
    if Services::get(cx).mock {
        AppModels::get(cx).toasts.update(cx, |t, cx| t.info(Message::new("toast-mock-action"), cx));
        return;
    }
    let (st, inst, path) = (st.clone(), inst.clone(), world_path.to_path_buf());
    let title = t(cx, "worlds-datapack-dialog").to_string();
    let filter = t(cx, "worlds-datapack-filter").to_string();
    cx.spawn(async move |cx| {
        let Some(files) = rfd::AsyncFileDialog::new().set_title(title).add_filter(filter, &["zip"]).pick_files().await
        else {
            return;
        };
        let sources: Vec<PathBuf> = files.iter().map(|f| f.path().to_path_buf()).collect();
        cx.update(|cx| {
            st.update(cx, |s, cx| {
                s.run(
                    &inst,
                    move || {
                        for src in &sources {
                            worlds::add_datapack(&path, src)?;
                        }
                        Ok(())
                    },
                    |_, _, _| {},
                    cx,
                )
            })
        });
    })
    .detach();
}

/// Copies the ticked library packs into the ticked worlds.
fn add_from_library(st: &Entity<WorldsState>, inst: &InstanceVm, cx: &mut App) {
    let (files, folders): (Vec<String>, Vec<String>) = {
        let s = st.read(cx);
        (s.lib_packs.iter().cloned().collect(), s.lib_worlds.iter().cloned().collect())
    };
    if files.is_empty() || folders.is_empty() {
        return;
    }
    let names: Vec<String> = {
        let s = st.read(cx);
        folders
            .iter()
            .map(|f| s.worlds.iter().find(|w| &w.info.folder == f).map(|w| w.info.name.clone()).unwrap_or(f.clone()))
            .collect()
    };
    let toast = Message::new("worlds-datapack-library-added")
        .arg("count", files.len() as u64)
        .arg("worlds", folders.len() as u64)
        .arg("list", names.join(", "));
    st.update(cx, |s, _| s.library_open = false);
    if Services::get(cx).mock {
        let titles: Vec<(String, String)> = st
            .read(cx)
            .library
            .iter()
            .flatten()
            .filter(|p| files.contains(&p.file_name))
            .map(|p| (p.file_name.clone(), p.title.clone().unwrap_or_default()))
            .collect();
        AppModels::get(cx).content.update(cx, |r, cx| {
            for f in &folders {
                for (file, title) in &titles {
                    r.add_mock_datapack(&inst.id, f, file, title, cx);
                }
            }
        });
        AppModels::get(cx).toasts.update(cx, |t, cx| t.push(ToastKind::Success, toast, None, cx));
        return;
    }
    let (Some(dir), Some(game)) = (inst.dir.clone(), inst.game_dir()) else { return };
    let id = inst.id.clone();
    st.update(cx, |s, cx| {
        s.run(
            inst,
            move || datapacks::add_to_worlds(&dir, &game, &files, &folders),
            move |_, _, cx| {
                AppModels::get(cx).toasts.update(cx, |t, cx| t.push(ToastKind::Success, toast, None, cx));
                crate::ui::instance_content::content_changed(&id, cx);
            },
            cx,
        )
    });
}

impl HermesApp {
    /// "From library" panel: the instance's downloaded data packs and the worlds to add them to.
    fn render_datapack_library(
        &self,
        inst: &InstanceVm,
        st: &Entity<WorldsState>,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let c = colors(cx);
        let s = st.read(cx);
        if !s.library_open {
            return None;
        }
        let library = s.library.clone();
        let (picked, worlds_picked) = (s.lib_packs.clone(), s.lib_worlds.clone());
        let worlds: Vec<(String, String)> =
            s.worlds.iter().map(|w| (w.info.folder.clone(), w.info.name.clone())).collect();
        let small = |text: SharedString| div().text_size(px(11.)).text_color(c.muted).child(text);
        let pack_rows: Vec<AnyElement> = match &library {
            None => vec![small(t(cx, "discover-loading")).into_any_element()],
            Some(l) if l.is_empty() => vec![small(t(cx, "worlds-datapack-library-empty")).into_any_element()],
            Some(l) => l
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let (st, file) = (st.clone(), p.file_name.clone());
                    Checkbox::new(("lib-pack", i))
                        .checked(picked.contains(&p.file_name))
                        .label(p.title.clone().unwrap_or_else(|| p.file_name.clone()))
                        .on_click(move |on, _, cx| {
                            let (on, file) = (*on, file.clone());
                            st.update(cx, |s, cx| {
                                if on {
                                    s.lib_packs.insert(file);
                                } else {
                                    s.lib_packs.remove(&file);
                                }
                                cx.notify();
                            });
                        })
                        .into_any_element()
                })
                .collect(),
        };
        let world_rows: Vec<AnyElement> = worlds
            .into_iter()
            .enumerate()
            .map(|(i, (folder, name))| {
                let st = st.clone();
                Checkbox::new(("lib-world", i))
                    .checked(worlds_picked.contains(&folder))
                    .label(name)
                    .on_click(move |on, _, cx| {
                        let (on, folder) = (*on, folder.clone());
                        st.update(cx, |s, cx| {
                            if on {
                                s.lib_worlds.insert(folder);
                            } else {
                                s.lib_worlds.remove(&folder);
                            }
                            cx.notify();
                        });
                    })
                    .into_any_element()
            })
            .collect();
        let ready = !picked.is_empty() && !worlds_picked.is_empty() && !locked;
        let (st_add, inst_add, st_close) = (st.clone(), inst.clone(), st.clone());
        Some(
            div()
                .id("datapack-library")
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(10.))
                .rounded(px(10.))
                .bg(c.surface2)
                .border_1()
                .border_color(c.border)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "worlds-datapack-library")))
                .children(pack_rows)
                .child(div().h(px(4.)))
                .child(small(t(cx, "worlds-datapack-library-worlds")))
                .children(world_rows)
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .pt(px(4.))
                        .child(
                            button(
                                "datapack-library-add",
                                ButtonKind::Primary,
                                Some(IconName::Plus),
                                ta(
                                    cx,
                                    "worlds-datapack-library-apply",
                                    crate::args![("worlds", worlds_picked.len() as i64)],
                                ),
                                true,
                                cx,
                            )
                            .when(!ready, |b| b.opacity(0.5).cursor_default())
                            .when(ready, |b| b.on_click(move |_, _, cx| add_from_library(&st_add, &inst_add, cx))),
                        )
                        .child(
                            button("datapack-library-close", ButtonKind::Ghost, None, t(cx, "action-cancel"), true, cx)
                                .on_click(move |_, _, cx| {
                                    st_close.update(cx, |s, cx| {
                                        s.library_open = false;
                                        cx.notify();
                                    })
                                }),
                        ),
                )
                .into_any_element(),
        )
    }
}

fn backup_label(b: &BackupInfo, cx: &App) -> SharedString {
    let when = b
        .created
        .and_then(|ts| time::OffsetDateTime::from_unix_timestamp(ts).ok())
        .map(|d| {
            let d = time::UtcOffset::current_local_offset().map(|o| d.to_offset(o)).unwrap_or(d);
            format!("{:04}-{:02}-{:02} {:02}:{:02}", d.year(), u8::from(d.month()), d.day(), d.hour(), d.minute())
        })
        .unwrap_or_default();
    format!("{} · {when} · {}", b.world_folder, format_bytes(b.size_bytes, cx)).into()
}

/// "More" menu of a world row.
fn world_menu(
    inst: &InstanceVm,
    w: &WorldInfo,
    st: &Entity<WorldsState>,
    locked: bool,
    cx: &mut Context<HermesApp>,
) -> Vec<MenuEntry> {
    let mock = Services::get(cx).mock;
    let mut entries = Vec::new();
    let path = w.path.clone();
    entries.push(MenuEntry::item(IconName::FolderOpen, t(cx, "action-open-folder"), move |_, _, cx| {
        if path.is_dir() {
            cx.open_with_system(&path);
        }
    }));
    let (i1, w1, s1) = (inst.clone(), w.clone(), st.clone());
    entries.push(
        MenuEntry::item(IconName::Archive, t(cx, "worlds-backup"), move |_, _, cx| {
            backup_job(&i1, &w1, s1.clone(), cx)
        })
        .disabled(locked || mock),
    );
    let others: Vec<InstanceVm> = AppModels::get(cx)
        .instances
        .read(cx)
        .instances
        .iter()
        .filter(|o| o.id != inst.id && o.dir.is_some() && o.bedrock.is_none())
        .cloned()
        .collect();
    if !others.is_empty() {
        entries.push(MenuEntry::Header(t(cx, "worlds-copy-to")));
        for o in others.into_iter().take(8) {
            let w2 = w.clone();
            let label = format!("{} · {}", o.name, o.mc_version);
            entries.push(MenuEntry::item(IconName::Copy, label, move |_, _, cx| copy_job(&w2, &o, cx)).disabled(mock));
        }
    }
    entries.push(MenuEntry::Separator);
    let (i3, w3, s3) = (inst.clone(), w.clone(), st.clone());
    entries.push(
        MenuEntry::item(IconName::Trash, t(cx, "worlds-delete"), move |_, _, cx| delete_world(&i3, &w3, &s3, cx))
            .danger()
            .disabled(locked || mock),
    );
    entries
}

/// Whether `p` is inside the instance's `saves/` (guards paths coming back from the UI).
pub fn is_world_path(inst_game_dir: &Path, p: &Path) -> bool {
    p.parent() == Some(&inst_game_dir.join(worlds::SAVES_DIR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_paths_must_be_direct_children_of_saves() {
        let g = Path::new("/i/.minecraft");
        assert!(is_world_path(g, Path::new("/i/.minecraft/saves/W")));
        assert!(!is_world_path(g, Path::new("/i/.minecraft/saves/W/region")));
        assert!(!is_world_path(g, Path::new("/i/.minecraft")));
    }

    #[test]
    fn mock_data_is_consistent() {
        assert_eq!(mock_worlds().len(), 4);
        assert!(mock_datapacks().iter().any(|p| !p.enabled));
    }
}
