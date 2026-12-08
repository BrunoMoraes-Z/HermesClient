//! Instance → Settings → Game & loader: change the Minecraft version, add/switch/remove the mod
//! loader and pick its version (recommended, latest or a specific build). Loader availability and
//! versions come from `hermes-meta`, like the New instance screen (whose helpers are reused).
//! Applying runs as an instance-locked job ([`crate::services::loader_change::run`]); mods made for
//! another loader are pointed out before applying and can be disabled afterwards.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use hermes_core::jobs::JobKind;
use hermes_core::{LoaderKind, Localize as _, Message};
use hermes_meta::{CachePolicy, LoaderVersion, VersionType};

use crate::i18n::{I18n, t, ta};
use crate::model::InstanceVm;
use crate::services::loader_change::{self as svc, GameLoaderChange, LoaderPick, ScannedMod};
use crate::services::toasts::ToastKind;
use crate::services::{AppModels, JobRequest, Services, user_error};
use crate::theme::colors;
use crate::ui::kit::{Tone, banner, checkbox, dropdown_menu, dropdown_trigger, field_label, float, segmented};
use crate::ui::new_instance_view::{Load, loader_version_label, mock_loader_versions, sort_recommended_first};
use crate::ui::widgets::{ButtonKind, button, icon};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Menu {
    Version,
    LoaderVersion,
}

/// Game version entry (manifest order, newest first).
#[derive(Debug, Clone)]
struct VersionRow {
    id: String,
    kind: VersionType,
}

/// Mods shown in the incompatibility banner.
const LISTED_MODS: usize = 5;

pub struct GameLoaderView {
    instance_id: String,
    name: String,
    dir: Option<PathBuf>,
    /// Values in `instance.toml` (or the mock instance).
    current: GameLoaderChange,
    read_only: bool,
    manifest: Load<Arc<Vec<VersionRow>>>,
    show_snapshots: bool,
    version: String,
    /// Raw, newest-first lists per `(game version, loader)`.
    lists: HashMap<(String, LoaderKind), Load<Arc<Vec<LoaderVersion>>>>,
    loader: LoaderKind,
    pick: LoaderPick,
    menu: Option<Menu>,
    backup_worlds: bool,
    worlds: Option<usize>,
    /// Enabled mods with their metadata formats.
    mods: Load<Arc<Vec<ScannedMod>>>,
    tasks: Vec<Task<()>>,
}

impl GameLoaderView {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            instance_id: String::new(),
            name: String::new(),
            dir: None,
            current: GameLoaderChange {
                game_version: String::new(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
            },
            read_only: false,
            manifest: Load::Idle,
            show_snapshots: false,
            version: String::new(),
            lists: HashMap::new(),
            loader: LoaderKind::Vanilla,
            pick: LoaderPick::Recommended,
            menu: None,
            backup_worlds: true,
            worlds: None,
            mods: Load::Idle,
            tasks: Vec::new(),
        }
    }

    fn mock(cx: &App) -> bool {
        Services::get(cx).mock
    }

    /// Follows the shown instance; resets the form when it (or its saved config) changes.
    pub fn ensure(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        let current = match inst.config.as_deref() {
            Some(cfg) => GameLoaderChange::current(cfg),
            None => GameLoaderChange {
                game_version: inst.mc_version.clone(),
                loader: inst.loader,
                loader_version: (!inst.loader_version.is_empty()).then(|| inst.loader_version.clone()),
            },
        };
        if self.instance_id == inst.id && self.current == current {
            return;
        }
        let same_instance = self.instance_id == inst.id;
        self.instance_id = inst.id.clone();
        self.name = inst.name.clone();
        self.dir = inst.dir.clone();
        self.read_only = inst.read_only;
        self.current = current.clone();
        self.reset(cx);
        if !same_instance {
            self.worlds = None;
            self.load_manifest(cx);
            self.count_worlds(cx);
        }
        self.scan_mods(cx);
    }

    /// Back to the saved values.
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.version = self.current.game_version.clone();
        self.loader = self.current.loader;
        self.pick = match &self.current.loader_version {
            Some(v) => LoaderPick::Specific(v.clone()),
            None => LoaderPick::Recommended,
        };
        self.menu = None;
        self.load_loader_lists(cx);
        cx.notify();
    }

    fn load_manifest(&mut self, cx: &mut Context<Self>) {
        if Self::mock(cx) {
            let rows = [
                ("1.21.4", VersionType::Release),
                ("1.21.1", VersionType::Release),
                ("24w46a", VersionType::Snapshot),
                ("1.20.1", VersionType::Release),
                ("1.16.5", VersionType::Release),
                ("1.12.2", VersionType::Release),
            ]
            .into_iter()
            .map(|(id, kind)| VersionRow { id: id.into(), kind })
            .collect();
            self.manifest = Load::Ready(Arc::new(rows));
            return;
        }
        self.manifest = Load::Loading;
        let meta = Services::get(cx).meta.clone();
        let task = crate::rt::spawn(cx, async move { meta.manifest(CachePolicy::Normal).await });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.manifest = match r {
                    Ok(Ok(m)) => Load::Ready(Arc::new(
                        m.versions.iter().map(|v| VersionRow { id: v.id.clone(), kind: v.kind }).collect(),
                    )),
                    Ok(Err(e)) => Load::Failed(cx.global::<I18n>().message(&e.message()).into()),
                    Err(e) => Load::Failed(e.to_string().into()),
                };
                cx.notify();
            });
        }));
    }

    /// Loader lists of the selected game version (each loader once).
    fn load_loader_lists(&mut self, cx: &mut Context<Self>) {
        let game = self.version.clone();
        if game.is_empty() {
            return;
        }
        for loader in LoaderKind::ALL.into_iter().filter(|l| *l != LoaderKind::Vanilla) {
            let key = (game.clone(), loader);
            if self.lists.contains_key(&key) {
                continue;
            }
            if Self::mock(cx) {
                self.lists.insert(key, Load::Ready(Arc::new(mock_loader_versions(&game, loader))));
                continue;
            }
            self.lists.insert(key.clone(), Load::Loading);
            let meta = Services::get(cx).meta.clone();
            let g = game.clone();
            let task = crate::rt::spawn(cx, async move { meta.loader_versions(loader, &g, CachePolicy::Normal).await });
            self.tasks.push(cx.spawn(async move |this, cx| {
                let r = task.await;
                let _ = this.update(cx, |this, cx| {
                    let v = match r {
                        Ok(Ok(v)) => Load::Ready(Arc::new(v)),
                        Ok(Err(e)) => Load::Failed(cx.global::<I18n>().message(&e.message()).into()),
                        Err(e) => Load::Failed(e.to_string().into()),
                    };
                    this.lists.insert(key, v);
                    cx.notify();
                });
            }));
        }
    }

    fn count_worlds(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else {
            self.worlds = Some(3);
            return;
        };
        let task = crate::rt::spawn_blocking(cx, move || {
            hermes_instance::worlds::list_worlds(&dir.join(hermes_instance::repo::GAME_DIR))
                .map(|w| w.len())
                .unwrap_or(0)
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(n) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.worlds = Some(n);
                    cx.notify();
                });
            }
        }));
    }

    fn scan_mods(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else {
            self.mods = Load::Ready(Arc::new(mock_mods()));
            return;
        };
        self.mods = Load::Loading;
        let task = crate::rt::spawn_blocking(cx, move || svc::scan_mods(&dir.join(hermes_instance::repo::GAME_DIR)));
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.mods = match r {
                    Ok(Ok(m)) => Load::Ready(Arc::new(m)),
                    Ok(Err(e)) => Load::Failed(cx.global::<I18n>().message(&e.message()).into()),
                    Err(e) => Load::Failed(e.to_string().into()),
                };
                cx.notify();
            });
        }));
    }

    fn list(&self, loader: LoaderKind) -> Option<&Load<Arc<Vec<LoaderVersion>>>> {
        self.lists.get(&(self.version.clone(), loader))
    }

    /// `Some(true)` supported, `Some(false)` not available for the version, `None` still loading.
    fn supported(&self, loader: LoaderKind) -> Option<bool> {
        if loader == LoaderKind::Vanilla {
            return Some(true);
        }
        let ready: HashMap<LoaderKind, Vec<LoaderVersion>> = match self.list(loader)? {
            Load::Ready(l) => HashMap::from([(loader, l.as_ref().clone())]),
            Load::Failed(_) => return Some(false),
            _ => return None,
        };
        Some(svc::supported_loaders(&ready).contains(&loader))
    }

    /// The change the form describes (`None` while the loader version is unresolved).
    fn pending(&self) -> Option<GameLoaderChange> {
        if self.version.is_empty() {
            return None;
        }
        let loader_version = if self.loader == LoaderKind::Vanilla {
            None
        } else {
            match self.list(self.loader)? {
                Load::Ready(list) => Some(svc::resolve_pick(&self.pick, list)?),
                _ => return None,
            }
        };
        Some(GameLoaderChange { game_version: self.version.clone(), loader: self.loader, loader_version })
    }

    fn busy(&self, cx: &App) -> bool {
        let m = AppModels::get(cx);
        m.sessions.read(cx).is_running(&self.instance_id) || m.jobs.read(cx).is_locked(&self.instance_id)
    }

    fn select_version(&mut self, id: String, cx: &mut Context<Self>) {
        self.version = id;
        self.menu = None;
        self.load_loader_lists(cx);
        // Keep the loader only if it exists for the new version (re-checked when lists arrive).
        if let LoaderPick::Specific(_) = self.pick {
            self.pick = LoaderPick::Recommended;
        }
        cx.notify();
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(change) = self.pending() else { return };
        if self.busy(cx) || self.read_only || change == self.current {
            return;
        }
        let title = svc::job_title(&self.name, &change);
        let Some(dir) = self.dir.clone() else {
            // Mock instance: nothing on disk to change.
            AppModels::get(cx)
                .toasts
                .update(cx, |t, cx| t.push(ToastKind::Success, Message::new("loader-applied"), None, cx));
            return;
        };
        let services = Services::get(cx);
        let req = svc::ApplyRequest {
            instance_id: self.instance_id.clone(),
            dir,
            backup_worlds: self.backup_worlds && change.game_version != self.current.game_version,
            change,
            dirs: services.dirs.clone(),
            http: services.http.clone(),
            global: cx.global::<crate::settings::AppSettings>().config.clone(),
        };
        let me = cx.entity().downgrade();
        AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(JobKind::InstallInstance, title).instance(req.instance_id.clone()),
                move |ctx| svc::run(req.clone(), ctx),
                move |(), cx: &mut App| {
                    AppModels::get(cx).instances.update(cx, |l, cx| l.refresh(cx));
                    AppModels::get(cx)
                        .toasts
                        .update(cx, |t, cx| t.push(ToastKind::Success, Message::new("loader-applied"), None, cx));
                    let _ = me.update(cx, |v, cx| v.scan_mods(cx));
                },
                cx,
            );
        });
        cx.notify();
    }

    fn disable_incompatible(&mut self, cx: &mut Context<Self>) {
        let Load::Ready(mods) = &self.mods else { return };
        let paths: Vec<PathBuf> = svc::incompatible(mods, self.current.loader).iter().map(|m| m.path.clone()).collect();
        let Some(dir) = self.dir.clone() else {
            self.mods = Load::Ready(Arc::new(Vec::new()));
            cx.notify();
            return;
        };
        if paths.is_empty() || self.busy(cx) {
            return;
        }
        let task = crate::rt::spawn_blocking(cx, move || svc::disable_mods(&dir, &paths));
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(Ok(n)) => {
                        AppModels::get(cx).toasts.update(cx, |t, cx| {
                            t.push(
                                ToastKind::Success,
                                Message::new("loader-mods-disabled").arg("count", n as i64),
                                None,
                                cx,
                            );
                        });
                    }
                    Ok(Err(e)) => {
                        let err = user_error(&e);
                        AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                    }
                    Err(_) => {}
                }
                crate::ui::instance_content::content_changed(&this.instance_id, cx);
                this.scan_mods(cx);
            });
        }));
    }

    fn loader_name(loader: LoaderKind, cx: &App) -> SharedString {
        match loader {
            LoaderKind::Vanilla => t(cx, "loader-vanilla"),
            other => other.display_name().into(),
        }
    }

    fn render_version_field(&self, locked: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let open = self.menu == Some(Menu::Version);
        let trigger = dropdown_trigger(
            "loader-mc-version",
            Some(IconName::Box),
            SharedString::from(format!("Minecraft {}", self.version)),
            open,
            cx,
            move |this, _, cx| {
                if !locked {
                    this.menu = if this.menu == Some(Menu::Version) { None } else { Some(Menu::Version) };
                    cx.notify();
                }
            },
        );
        let menu = match (&self.manifest, open) {
            (Load::Ready(rows), true) => {
                let show_snapshots = self.show_snapshots;
                let rows: Vec<VersionRow> = rows
                    .iter()
                    .filter(|r| {
                        r.kind == VersionType::Release
                            || (show_snapshots && r.kind == VersionType::Snapshot)
                            || r.id == self.current.game_version
                    })
                    .cloned()
                    .collect();
                let items = rows
                    .iter()
                    .map(|r| {
                        let label: SharedString = if r.id == self.current.game_version {
                            format!("{}  ·  {}", r.id, t(cx, "loader-current")).into()
                        } else {
                            r.id.clone().into()
                        };
                        (label, r.id == self.version)
                    })
                    .collect();
                Some(float(dropdown_menu("loader-mc-items", items, cx, move |this, i, _, cx| {
                    if let Some(r) = rows.get(i) {
                        this.select_version(r.id.clone(), cx);
                    }
                })))
            }
            _ => None,
        };
        let failed = match &self.manifest {
            Load::Failed(m) => Some(m.clone()),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field_label(t(cx, "loader-mc-version"), &c))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().relative().w(px(280.)).child(trigger).when_some(menu, |d, m| d.child(m)))
                    .child(checkbox(
                        "loader-show-snapshots",
                        t(cx, "loader-show-snapshots"),
                        self.show_snapshots,
                        None,
                        cx,
                        |this, on, _, cx| {
                            this.show_snapshots = on;
                            cx.notify();
                        },
                    )),
            )
            .when_some(failed, |d, m| d.child(banner(Tone::Danger, m, None, &c)))
            .into_any_element()
    }

    fn render_loader_field(&self, locked: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let options: Vec<(SharedString, bool, bool)> = LoaderKind::ALL
            .iter()
            .map(|l| (Self::loader_name(*l, cx), *l == self.loader, !locked && self.supported(*l) == Some(true)))
            .collect();
        let seg = segmented("loader-kind", options, true, cx, |this, i, _, cx| {
            this.loader = LoaderKind::ALL[i];
            this.pick = LoaderPick::Recommended;
            this.menu = None;
            cx.notify();
        });
        let loading = LoaderKind::ALL.iter().any(|l| self.supported(*l).is_none());
        let unavailable: Vec<&str> =
            LoaderKind::ALL.iter().filter(|l| self.supported(**l) == Some(false)).map(|l| l.display_name()).collect();
        let hint: Option<SharedString> = if loading {
            Some(t(cx, "loader-checking"))
        } else if !unavailable.is_empty() {
            Some(ta(
                cx,
                "loader-unavailable",
                crate::args![("loaders", unavailable.join(", ")), ("version", self.version.clone())],
            ))
        } else {
            None
        };
        let version_field: AnyElement = if self.loader == LoaderKind::Vanilla {
            div()
                .flex()
                .items_center()
                .h(px(36.))
                .px(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(c.border)
                .text_color(c.muted)
                .child(t(cx, "loader-vanilla-note"))
                .into_any_element()
        } else {
            match self.list(self.loader) {
                Some(Load::Ready(raw)) => {
                    let raw = raw.clone();
                    let resolved = svc::resolve_pick(&self.pick, &raw);
                    let open = self.menu == Some(Menu::LoaderVersion);
                    let label: SharedString = match (&self.pick, &resolved) {
                        (LoaderPick::Recommended, Some(v)) => {
                            ta(cx, "loader-pick-recommended", crate::args![("version", v.clone())])
                        }
                        (LoaderPick::Latest, Some(v)) => {
                            ta(cx, "loader-pick-latest", crate::args![("version", v.clone())])
                        }
                        (LoaderPick::Specific(_), Some(v)) => loader_version_label(v, &raw, cx),
                        (_, None) => t(cx, "newinst-loader-version-none"),
                    };
                    // Recommended, Latest, then every build (recommended/stable first).
                    let mut picks = vec![LoaderPick::Recommended, LoaderPick::Latest];
                    let sorted = sort_recommended_first(raw.as_ref().clone());
                    picks.extend(sorted.iter().take(200).map(|l| LoaderPick::Specific(l.version.clone())));
                    let items = picks
                        .iter()
                        .map(|p| {
                            let label: SharedString = match p {
                                LoaderPick::Recommended => ta(
                                    cx,
                                    "loader-pick-recommended",
                                    crate::args![("version", svc::resolve_pick(p, &raw).unwrap_or_default())],
                                ),
                                LoaderPick::Latest => ta(
                                    cx,
                                    "loader-pick-latest",
                                    crate::args![("version", svc::resolve_pick(p, &raw).unwrap_or_default())],
                                ),
                                LoaderPick::Specific(v) => loader_version_label(v, &raw, cx),
                            };
                            (label, *p == self.pick)
                        })
                        .collect();
                    div()
                        .relative()
                        .child(dropdown_trigger("loader-version", None, label, open, cx, move |this, _, cx| {
                            if !locked {
                                this.menu = if this.menu == Some(Menu::LoaderVersion) {
                                    None
                                } else {
                                    Some(Menu::LoaderVersion)
                                };
                                cx.notify();
                            }
                        }))
                        .when(open, |d| {
                            d.child(float(dropdown_menu("loader-version-items", items, cx, move |this, i, _, cx| {
                                if let Some(p) = picks.get(i) {
                                    this.pick = p.clone();
                                }
                                this.menu = None;
                                cx.notify();
                            })))
                        })
                        .into_any_element()
                }
                Some(Load::Failed(m)) => banner(Tone::Danger, m.clone(), None, &c).into_any_element(),
                _ => div()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .text_color(c.muted)
                    .child(t(cx, "newinst-loader-loading"))
                    .into_any_element(),
            }
        };
        let version_title: SharedString = if self.loader == LoaderKind::Vanilla {
            t(cx, "newinst-loader-version")
        } else {
            ta(cx, "newinst-loader-version-of", crate::args![("loader", self.loader.display_name())])
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(field_label(t(cx, "newinst-mod-loader"), &c))
            .child(seg)
            .when_some(hint, |d, h| d.child(div().text_size(px(12.)).text_color(c.subtle).child(h)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .w(px(380.))
                    .child(field_label(version_title, &c))
                    .child(version_field),
            )
            .into_any_element()
    }

    /// Warnings about the pending change (game version, mods of another loader).
    fn render_warnings(&self, pending: Option<&GameLoaderChange>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let c = colors(cx);
        let mut out = Vec::new();
        let Some(p) = pending else { return out };
        if p.game_version != self.current.game_version {
            let mut w = banner(
                Tone::Warning,
                ta(
                    cx,
                    "loader-version-warning",
                    crate::args![("from", self.current.game_version.clone()), ("to", p.game_version.clone())],
                ),
                None,
                &c,
            );
            if self.worlds.is_some_and(|n| n > 0) {
                let n = self.worlds.unwrap_or(0) as i64;
                w = w.flex_wrap().child(div().w_full().pl(px(26.)).child(checkbox(
                    "loader-backup-worlds",
                    ta(cx, "loader-backup-worlds", crate::args![("count", n)]),
                    self.backup_worlds,
                    None,
                    cx,
                    |this, on, _, cx| {
                        this.backup_worlds = on;
                        cx.notify();
                    },
                )));
            }
            out.push(w.into_any_element());
        }
        if p.loader != self.current.loader
            && let Load::Ready(mods) = &self.mods
        {
            let bad = svc::incompatible(mods, p.loader);
            if !bad.is_empty() {
                let text = if p.loader == LoaderKind::Vanilla {
                    ta(cx, "loader-remove-warning", crate::args![("count", bad.len() as i64)])
                } else {
                    ta(
                        cx,
                        "loader-switch-warning",
                        crate::args![("count", bad.len() as i64), ("loader", p.loader.display_name())],
                    )
                };
                out.push(banner(Tone::Warning, text, None, &c).into_any_element());
            }
        }
        out
    }

    /// Mods of the *current* loader that will not load (after removing/switching the loader).
    fn render_incompatible(&self, locked: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = colors(cx);
        let Load::Ready(mods) = &self.mods else { return None };
        let bad = svc::incompatible(mods, self.current.loader);
        if bad.is_empty() {
            return None;
        }
        let mut names: Vec<String> = bad.iter().take(LISTED_MODS).map(|m| m.name.clone()).collect();
        if bad.len() > LISTED_MODS {
            names.push(
                cx.global::<I18n>().t_args("loader-more", crate::args![("count", (bad.len() - LISTED_MODS) as i64)]),
            );
        }
        let made_for: Vec<&str> = {
            let mut v: Vec<&str> = Vec::new();
            for m in &bad {
                if let Some(l) = svc::made_for(&m.formats).map(LoaderKind::display_name)
                    && !v.contains(&l)
                {
                    v.push(l);
                }
            }
            v
        };
        let text = ta(
            cx,
            "loader-inactive-mods",
            crate::args![
                ("count", bad.len() as i64),
                ("loader", Self::loader_name(self.current.loader, cx).to_string()),
                ("made", made_for.join(", "))
            ],
        );
        let action = button(
            "loader-disable-mods",
            ButtonKind::Secondary,
            Some(IconName::PowerOff),
            t(cx, "loader-disable-mods"),
            true,
            cx,
        )
        .when(locked, |b| b.opacity(0.5))
        .when(!locked, |b| b.on_click(cx.listener(|this, _, _, cx| this.disable_incompatible(cx))));
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(banner(Tone::Warning, text, Some(action.into_any_element()), &c))
                .child(div().pl(px(14.)).text_size(px(12.)).text_color(c.muted).child(names.join(" · ")))
                .into_any_element(),
        )
    }
}

/// Mock mods (two Fabric mods, one Forge mod) so the screens have content.
fn mock_mods() -> Vec<ScannedMod> {
    use hermes_instance::content::ModFormat;
    vec![
        ScannedMod { path: "sodium.jar".into(), name: "Sodium".into(), formats: vec![ModFormat::Fabric] },
        ScannedMod { path: "fabric-api.jar".into(), name: "Fabric API".into(), formats: vec![ModFormat::Fabric] },
        ScannedMod { path: "jei.jar".into(), name: "Just Enough Items".into(), formats: vec![ModFormat::ModsToml] },
    ]
}

/// The Game & loader page of the instance Settings tab (one view kept by the shell).
pub fn render(
    app: &mut crate::app::HermesApp,
    inst: &InstanceVm,
    cx: &mut Context<crate::app::HermesApp>,
) -> AnyElement {
    let view = app.screen::<GameLoaderView>(cx, |cx| cx.new(GameLoaderView::new));
    view.update(cx, |v, cx| v.ensure(inst, cx));
    view.into_any_element()
}

impl Render for GameLoaderView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A loader the chosen game version does not have falls back to Vanilla.
        if self.supported(self.loader) == Some(false) {
            self.loader = LoaderKind::Vanilla;
            self.pick = LoaderPick::Recommended;
        }
        let c = colors(cx);
        let running = AppModels::get(cx).sessions.read(cx).is_running(&self.instance_id);
        let job = AppModels::get(cx).jobs.read(cx).is_locked(&self.instance_id);
        let locked = running || job || self.read_only;
        let pending = self.pending();
        let dirty = pending.as_ref().is_some_and(|p| *p != self.current)
            || self.version != self.current.game_version
            || self.loader != self.current.loader;
        let can_apply = !locked && pending.as_ref().is_some_and(|p| *p != self.current);
        let current: SharedString = match (&self.current.loader, &self.current.loader_version) {
            (LoaderKind::Vanilla, _) | (_, None) => {
                format!("Minecraft {} · {}", self.current.game_version, Self::loader_name(LoaderKind::Vanilla, cx))
                    .into()
            }
            (l, Some(v)) => format!("Minecraft {} · {} {v}", self.current.game_version, l.display_name()).into(),
        };
        let status: Option<AnyElement> = if running {
            Some(banner(Tone::Warning, t(cx, "loader-running"), None, &c).into_any_element())
        } else if job {
            Some(banner(Tone::Info, t(cx, "loader-busy"), None, &c).into_any_element())
        } else {
            None
        };
        let warnings = self.render_warnings(pending.as_ref(), cx);
        let incompatible = self.render_incompatible(locked, cx);
        let version_field = self.render_version_field(locked, cx);
        let loader_field = self.render_loader_field(locked, cx);
        div()
            .id("game-loader")
            .flex()
            .flex_col()
            .gap(px(14.))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.menu.take().is_some() {
                    cx.notify();
                }
            }))
            .when_some(incompatible, |d, b| d.child(b))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .p(px(20.))
                    .rounded(px(12.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border)
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(t(cx, "inst-settings-game")),
                                    )
                                    .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "loader-desc"))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .h(px(24.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .bg(c.surface2)
                                    .border_1()
                                    .border_color(c.border)
                                    .text_size(px(12.))
                                    .text_color(c.muted)
                                    .child(icon(IconName::Layers, 13., c.muted))
                                    .child(current),
                            ),
                    )
                    .when_some(status, |d, s| d.child(s))
                    .child(version_field)
                    .child(loader_field)
                    .children(warnings)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .pt(px(4.))
                            .child(
                                button("loader-reset", ButtonKind::Ghost, None, t(cx, "loader-reset"), false, cx)
                                    .when(!dirty, |b| b.opacity(0.5))
                                    .when(dirty, |b| b.on_click(cx.listener(|this, _, _, cx| this.reset(cx)))),
                            )
                            .child(
                                button(
                                    "loader-apply",
                                    ButtonKind::Primary,
                                    Some(IconName::Download),
                                    t(cx, "loader-apply"),
                                    false,
                                    cx,
                                )
                                .when(!can_apply, |b| b.opacity(0.5))
                                .when(can_apply, |b| b.on_click(cx.listener(|this, _, _, cx| this.apply(cx)))),
                            ),
                    ),
            )
    }
}
