//! Instance → Content tab (prototype frame 03): mods / resource packs / shaders from disk with the
//! `hermes.lock` index, enable/disable/remove (with undo), hash status, Modrinth update check and
//! updates as jobs, "Add file", selection and the floating batch bar.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, Hsla, Image, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, PathPromptOptions, SharedString, StatefulInteractiveElement, Styled, StyledImage as _,
    Subscription, Task, WeakEntity, Window, div, img, px,
};
use hermes_core::jobs::JobKind;
use hermes_core::{LoaderKind, Message};
use hermes_instance::content::ContentKind as DiskKind;

use crate::app::{ContentKind, HermesApp, InstanceTab, ModFilter, Route, click};
use crate::i18n::{I18n, t, ta};
use crate::model::{ContentIconSource, ContentSource, ContentStatus, InstanceVm, ModUpdate, ModVm};
use crate::services::content::{self as svc, UpdateReport};
use crate::services::content_icons::ContentIcons;
use crate::services::content_watch::{POLL_INTERVAL, folder_signature};
use crate::services::toasts::{ToastAction, ToastKind};
use crate::services::{AppModels, JobRequest, Services, user_error};
use crate::theme::{colors, hsla};
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, button, icon, icon_button, section_label, tag};

const COL_CHECK: f32 = 36.;
const COL_TOGGLE: f32 = 64.;
const COL_VERSION: f32 = 180.;
const COL_SOURCE: f32 = 122.;
const COL_STATUS: f32 = 160.;
const COL_ACTIONS: f32 = 70.;

/// Folder kind of a tab (`None` for jar mods, which live in `instance.toml`).
fn disk_kind(k: ContentKind) -> Option<DiskKind> {
    match k {
        ContentKind::Mods => Some(DiskKind::Mod),
        ContentKind::ResourcePacks => Some(DiskKind::ResourcePack),
        ContentKind::Shaders => Some(DiskKind::ShaderPack),
        ContentKind::JarMods => None,
    }
}

/// Content tab state (one instance at a time).
///
/// The list is cached here and reloaded when the instance's content revision moves
/// ([`ContentRevisions`]: installs, updates, loader changes, add/remove/enable/disable), when a
/// manual download is placed, and — while the tab is visible — when the content folders change on
/// disk behind our back (polled [`folder_signature`]).
pub struct ContentState {
    pub instance_id: String,
    pub items: HashMap<DiskKind, Vec<ModVm>>,
    pub loading: bool,
    /// Update check results: sha1 → update; sha1s known on Modrinth.
    pub updates: HashMap<String, ModUpdate>,
    pub known: HashSet<String>,
    /// sha1 → Modrinth project id found by the hash lookup (icons of local files).
    pub projects: HashMap<String, String>,
    pub checked: bool,
    pub filter: Entity<InputState>,
    /// (`ContentRevisions` revision, `MissingFiles::placed_revision`) last loaded.
    seen_rev: (u64, u64),
    /// Instance directory (`None` in mock mode).
    dir: Option<PathBuf>,
    /// Folder signature taken right before the last load (outside changes are detected against it).
    signature: Option<u64>,
    app: WeakEntity<HermesApp>,
    load_task: Option<Task<()>>,
    watch_task: Option<Task<()>>,
    check_task: Option<Task<()>>,
    _sub: Subscription,
}

impl ContentState {
    fn new(app: WeakEntity<HermesApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe(&filter, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            instance_id: String::new(),
            items: HashMap::new(),
            loading: false,
            updates: HashMap::new(),
            known: HashSet::new(),
            projects: HashMap::new(),
            checked: false,
            filter,
            seen_rev: (0, 0),
            dir: None,
            signature: None,
            app,
            load_task: None,
            watch_task: None,
            check_task: None,
            _sub: sub,
        }
    }

    /// Switches to another instance (clears everything and reloads), or reloads the same one when
    /// its content revision moved.
    fn ensure(&mut self, inst: &InstanceVm, rev: (u64, u64), cx: &mut Context<Self>) {
        if self.instance_id == inst.id {
            if self.seen_rev != rev {
                self.seen_rev = rev;
                self.reload(inst.dir.clone(), cx);
            }
            return;
        }
        self.seen_rev = rev;
        self.instance_id = inst.id.clone();
        self.items.clear();
        self.updates.clear();
        self.known.clear();
        self.projects.clear();
        self.checked = false;
        self.signature = None;
        self.check_task = None;
        self.reload(inst.dir.clone(), cx);
        self.watch_task = inst.dir.is_some().then(|| Self::watch(cx));
    }

    /// Reloads the three kinds from disk (mock: mock mods plus what was "installed" this session).
    pub fn reload(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        self.dir = dir.clone();
        let Some(dir) = dir else {
            let mut mods = crate::mock::mods();
            mods.extend(AppModels::get(cx).content.read(cx).mock_added(&self.instance_id).iter().cloned());
            self.items.insert(DiskKind::Mod, mods);
            self.items.insert(DiskKind::ResourcePack, Vec::new());
            self.items.insert(DiskKind::ShaderPack, Vec::new());
            cx.notify();
            return;
        };
        self.loading = true;
        let id = self.instance_id.clone();
        let task = crate::rt::spawn_blocking(cx, move || {
            // Signature first: a change racing with the scan is seen by the next poll.
            let signature = folder_signature(&dir.join(hermes_instance::repo::GAME_DIR));
            let mut out = HashMap::new();
            for k in DiskKind::ALL {
                out.insert(k, svc::load(&dir, k));
            }
            (signature, out)
        });
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.instance_id != id {
                    return;
                }
                s.loading = false;
                if let Ok((signature, map)) = result {
                    s.signature = Some(signature);
                    for (k, r) in map {
                        match r {
                            Ok(mut list) => {
                                for m in list.iter_mut() {
                                    s.apply_check(m);
                                }
                                s.items.insert(k, list);
                            }
                            Err(e) => {
                                let err = user_error(&e);
                                AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                            }
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Polls the content folders every [`POLL_INTERVAL`] while this instance's Content tab is the
    /// visible page; reloads when they changed on disk. Ends with the state (task dropped).
    fn watch(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                let alive = this.update(cx, |s, cx| {
                    if s.is_visible(cx) {
                        s.check_folders(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
    }

    fn is_visible(&self, cx: &App) -> bool {
        let Some(app) = self.app.upgrade() else { return false };
        matches!(
            app.read(cx).history.page(),
            Route::Instance { id, tab: InstanceTab::Content } if id == self.instance_id
        )
    }

    /// One poll: lists the folders off the UI thread and reloads when the signature moved.
    fn check_folders(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.check_task.is_some() {
            return;
        }
        let (Some(dir), Some(before)) = (self.dir.clone(), self.signature) else { return };
        let id = self.instance_id.clone();
        let task = crate::rt::spawn_blocking(cx, move || folder_signature(&dir.join(hermes_instance::repo::GAME_DIR)));
        self.check_task = Some(cx.spawn(async move |this, cx| {
            let now = task.await;
            let _ = this.update(cx, |s, cx| {
                s.check_task = None;
                if s.instance_id != id || s.loading || s.signature != Some(before) {
                    return;
                }
                if let Ok(now) = now
                    && now != before
                {
                    tracing::debug!(instance = %id, "content folders changed on disk; reloading");
                    let dir = s.dir.clone();
                    s.reload(dir, cx);
                }
            });
        }));
    }

    fn apply_check(&self, m: &mut ModVm) {
        let Some(sha) = m.sha1.as_deref() else { return };
        if m.icon == ContentIconSource::File
            && let Some(project) = self.projects.get(sha)
        {
            m.icon = ContentIconSource::Modrinth(project.clone());
        }
        if let Some(u) = self.updates.get(sha) {
            m.update = Some(u.clone());
            m.status = ContentStatus::UpdateAvailable;
        } else if self.known.contains(sha) {
            m.status = ContentStatus::Verified;
            if m.source == ContentSource::Local {
                m.source = ContentSource::Modrinth;
            }
        } else if self.checked && m.source == ContentSource::Local {
            m.status = ContentStatus::Unverified;
        }
    }

    fn apply_report(&mut self, report: UpdateReport, cx: &mut Context<Self>) {
        self.checked = true;
        self.known = report.known.into_iter().collect();
        self.projects = report.sources.into_iter().map(|(sha, (project, _))| (sha, project)).collect();
        self.updates = report.updates;
        let mut items = std::mem::take(&mut self.items);
        for list in items.values_mut() {
            for m in list.iter_mut() {
                self.apply_check(m);
            }
        }
        self.items = items;
        cx.notify();
    }

    pub fn list(&self, kind: ContentKind) -> &[ModVm] {
        disk_kind(kind).and_then(|k| self.items.get(&k)).map(Vec::as_slice).unwrap_or(&[])
    }
}

fn state(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> Entity<ContentState> {
    app.screen::<ContentState>(cx, |cx| {
        let weak = cx.entity().downgrade();
        cx.new(|cx| ContentState::new(weak, window, cx))
    })
}

/// Marks an instance's content as changed: its Content tab (and Discover's "Installed" badges)
/// reload from disk.
pub fn content_changed(instance_id: &str, cx: &mut App) {
    AppModels::get(cx).content.update(cx, |r, cx| r.bump(instance_id, cx));
}

fn mod_matches(filter: ModFilter, m: &ModVm, query: &str) -> bool {
    let filter_ok = match filter {
        ModFilter::All => true,
        ModFilter::Updates => m.status == ContentStatus::UpdateAvailable,
        ModFilter::Disabled => !m.enabled,
        ModFilter::Alerts => m.status == ContentStatus::Unverified,
    };
    filter_ok
        && (query.is_empty()
            || m.name.to_lowercase().contains(query)
            || m.file_name.to_lowercase().contains(query)
            || m.author.as_deref().is_some_and(|a| a.to_lowercase().contains(query)))
}

impl HermesApp {
    pub fn render_content_tab(&mut self, inst: &InstanceVm, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let jar_mods = crate::services::jarmods::applicable(&inst.mc_version, inst.config.as_deref());
        if self.content_kind == ContentKind::JarMods && !jar_mods {
            self.content_kind = ContentKind::Mods;
        }
        let st = state(self, window, cx);
        let models = AppModels::get(cx);
        let rev = (models.content.read(cx).revision(&inst.id), models.missing.read(cx).placed_revision);
        st.update(cx, |s, cx| s.ensure(inst, rev, cx));
        let (mods, counts, loading, query) = {
            let s = st.read(cx);
            (
                s.list(self.content_kind).to_vec(),
                [ContentKind::Mods, ContentKind::ResourcePacks, ContentKind::Shaders].map(|k| s.list(k).len()),
                s.loading,
                s.filter.read(cx).value().to_lowercase(),
            )
        };
        let placeholder = ta(cx, "content-filter-placeholder", crate::args![("count", mods.len() as i64)]);
        st.update(cx, |s, cx| s.filter.update(cx, |f, cx| f.set_placeholder(placeholder, window, cx)));
        let updates = mods.iter().filter(|m| m.status == ContentStatus::UpdateAvailable).count();
        let disabled = mods.iter().filter(|m| !m.enabled).count();
        let alerts = mods.iter().filter(|m| m.status == ContentStatus::Unverified).count();
        // Content stays editable while the game runs (files the game holds open fail with
        // `InstanceError::InUse`); jar mods rewrite the game jar, so they wait for it to close.
        let running = AppModels::get(cx).sessions.read(cx).is_running(&inst.id);
        let locked = inst.read_only;

        let mut kinds = vec![
            (ContentKind::Mods, t(cx, "content-kind-mods"), counts[0]),
            (ContentKind::ResourcePacks, t(cx, "content-kind-resource-packs"), counts[1]),
            (ContentKind::Shaders, t(cx, "content-kind-shaders"), counts[2]),
        ];
        if jar_mods {
            let n = self.jar_mod_count(inst, cx);
            kinds.push((ContentKind::JarMods, t(cx, "content-kind-jar-mods"), n));
        }
        let kind_tabs = kinds
            .into_iter()
            .enumerate()
            .map(|(i, (kind, label, count))| {
                let active = self.content_kind == kind;
                div()
                    .id(("content-kind", i))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(c.surface2))
                    .child(
                        div()
                            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .text_color(if active { c.text } else { c.muted })
                            .child(label),
                    )
                    .child(div().text_size(px(11.)).text_color(c.subtle).child(count.to_string()))
                    .on_click(click(cx, move |this, _, cx| {
                        this.content_kind = kind;
                        this.selected_mods.clear();
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        if self.content_kind == ContentKind::JarMods {
            return self.render_jar_mods(inst, kind_tabs, locked || running, window, cx);
        }
        let icons = self.screen::<ContentIcons>(cx, |cx| cx.new(ContentIcons::new));

        let filter_chip = |i: usize,
                           f: ModFilter,
                           label: SharedString,
                           glyph: Option<IconName>,
                           fg: Hsla,
                           bg: Hsla,
                           cx: &mut Context<Self>| {
            let active = self.mod_filter == f;
            div()
                .id(("mod-filter", i))
                .flex()
                .items_center()
                .gap(px(5.))
                .h(px(26.))
                .px(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .bg(if active && f == ModFilter::All { c.surface3 } else { bg })
                .border_1()
                .border_color(if active { fg } else { gpui_kit::transparent_black() })
                .text_size(px(12.))
                .text_color(fg)
                .when_some(glyph, |d, g| d.child(icon(g, 13., fg)))
                .child(label)
                .on_click(click(cx, move |this, _, cx| {
                    this.mod_filter = f;
                    cx.notify();
                }))
        };

        let rows: Vec<AnyElement> = mods
            .iter()
            .enumerate()
            .filter(|(_, m)| mod_matches(self.mod_filter, m, &query))
            .map(|(i, m)| {
                // Only rows that render ask for their icon (lazy, batched).
                let image = icons.update(cx, |s, cx| s.icon(m, cx));
                self.render_mod_row(i, m, image, locked, cx)
            })
            .collect();
        let empty = rows.is_empty();
        let empty_text = if loading {
            t(cx, "content-loading")
        } else if mods.is_empty() {
            t(cx, "content-empty")
        } else {
            t(cx, "content-no-results")
        };
        let body = div()
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(34.))
                    .px(px(14.))
                    .border_b_1()
                    .border_color(c.border)
                    .child(div().w(px(COL_CHECK)))
                    .child(div().w(px(COL_TOGGLE)).child(section_label(t(cx, "content-col-active"), &c)))
                    .child(div().flex_1().child(section_label(t(cx, "content-col-name"), &c)))
                    .child(div().w(px(COL_VERSION)).child(section_label(t(cx, "content-col-version"), &c)))
                    .child(div().w(px(COL_SOURCE)).child(section_label(t(cx, "content-col-source"), &c)))
                    .child(div().w(px(COL_STATUS)).child(section_label(t(cx, "content-col-status"), &c)))
                    .child(div().w(px(COL_ACTIONS))),
            )
            .children(rows)
            .when(empty, |d| d.child(div().p(px(24.)).text_color(c.muted).child(empty_text)));

        let iid = inst.id.clone();
        let iid2 = inst.id.clone();
        let iid3 = inst.id.clone();
        let filter_input = st.read(cx).filter.clone();
        let missing_files = self.render_missing_files(inst, locked, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .px(px(28.))
            .py(px(18.))
            .when(running, |d| d.child(running_content_banner(cx)))
            .when_some(missing_files, |d, b| d.child(b))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .children(kind_tabs)
                    .child(div().flex_1())
                    .child(
                        button(
                            "content-add-file",
                            ButtonKind::Secondary,
                            Some(IconName::FilePlus),
                            t(cx, "content-add-file"),
                            false,
                            cx,
                        )
                        .when(!locked, |b| b.on_click(click(cx, move |this, _, cx| this.add_content_files(&iid, cx)))),
                    )
                    .child(div().w(px(6.)))
                    .child(
                        button(
                            "content-browse",
                            ButtonKind::Primary,
                            Some(IconName::Plus),
                            t(cx, "content-browse"),
                            false,
                            cx,
                        )
                        .on_click(click(cx, move |this, _, cx| {
                            this.discover_for = Some(iid3.clone());
                            let ptype = match this.content_kind {
                                ContentKind::ResourcePacks => hermes_platforms::ProjectType::ResourcePack,
                                ContentKind::Shaders => hermes_platforms::ProjectType::Shader,
                                ContentKind::Mods | ContentKind::JarMods => hermes_platforms::ProjectType::Mod,
                            };
                            crate::ui::discover::open_for_instance(this, &iid3, Some(ptype), cx)
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(280.)).child(Input::new(&filter_input).prefix(icon(
                        IconName::Search,
                        15.,
                        c.muted,
                    ))))
                    .child(filter_chip(0, ModFilter::All, t(cx, "content-filter-all"), None, c.text, c.surface2, cx))
                    .child(filter_chip(
                        1,
                        ModFilter::Updates,
                        ta(cx, "content-filter-updates", crate::args![("count", updates as i64)]),
                        Some(IconName::CircleArrowUp),
                        c.warning,
                        c.warning_soft,
                        cx,
                    ))
                    .child(filter_chip(
                        2,
                        ModFilter::Disabled,
                        ta(cx, "content-filter-disabled", crate::args![("count", disabled as i64)]),
                        None,
                        c.muted,
                        c.surface2,
                        cx,
                    ))
                    .child(filter_chip(
                        3,
                        ModFilter::Alerts,
                        ta(cx, "content-filter-alerts", crate::args![("count", alerts as i64)]),
                        Some(IconName::ShieldAlert),
                        c.danger,
                        c.danger_soft,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(
                        button(
                            "content-check-updates",
                            ButtonKind::Ghost,
                            Some(IconName::RefreshCw),
                            t(cx, "content-check-updates"),
                            false,
                            cx,
                        )
                        .on_click(click(cx, move |this, _, cx| this.check_content_updates(&iid2, cx))),
                    )
                    .child(
                        button(
                            "content-update-all",
                            ButtonKind::Secondary,
                            Some(IconName::Download),
                            t(cx, "content-update-all"),
                            false,
                            cx,
                        )
                        .when(!locked && updates > 0, |b| {
                            b.on_click(click(cx, |this, _, cx| {
                                let all: Vec<usize> = this
                                    .current_mods(cx)
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, m)| m.update.is_some())
                                    .map(|(i, _)| i)
                                    .collect();
                                this.update_mods(&all, cx);
                            }))
                        }),
                    ),
            )
            .child(body)
            .into_any_element()
    }

    fn content_state(&self, cx: &App) -> Option<Entity<ContentState>> {
        self.screen_existing::<ContentState>(cx)
    }

    /// Mods of the visible kind (empty when the tab was never opened).
    fn current_mods(&self, cx: &App) -> Vec<ModVm> {
        self.content_state(cx).map(|s| s.read(cx).list(self.content_kind).to_vec()).unwrap_or_default()
    }

    fn current_instance(&self, cx: &App) -> Option<InstanceVm> {
        let Route::Instance { id, .. } = &self.history.current else { return None };
        AppModels::get(cx).instances.read(cx).get(id).cloned()
    }

    fn render_mod_row(
        &self,
        index: usize,
        m: &ModVm,
        image: Option<Arc<Image>>,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let selected = self.selected_mods.contains(&index);
        let entity = cx.entity();
        let entity2 = entity.clone();
        let dim = !m.enabled;
        let (src_icon, src_label) = match m.source {
            ContentSource::Modrinth => (IconName::Compass, "Modrinth"),
            ContentSource::CurseForge => (IconName::Flame, "CurseForge"),
            ContentSource::Local => (IconName::HardDrive, "Local"),
        };
        let src_label: SharedString =
            if m.source == ContentSource::Local { t(cx, "content-source-local") } else { src_label.into() };
        let status: AnyElement = if !m.enabled {
            tag(t(cx, "content-status-disabled"), None, c.subtle, c.surface2).into_any_element()
        } else {
            match m.status {
                ContentStatus::Verified => div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(icon(IconName::ShieldCheck, 14., c.success))
                    .child(t(cx, "content-status-verified"))
                    .into_any_element(),
                ContentStatus::UpdateAvailable => {
                    tag(t(cx, "content-status-update"), Some(IconName::CircleArrowUp), c.warning, c.warning_soft)
                        .into_any_element()
                }
                ContentStatus::Unverified => {
                    tag(t(cx, "content-status-unverified"), Some(IconName::ShieldX), c.danger, c.danger_soft)
                        .into_any_element()
                }
                ContentStatus::Pending => div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(c.subtle)
                    .child(icon(IconName::Shield, 14., c.subtle))
                    .child(t(cx, "content-status-pending"))
                    .into_any_element(),
            }
        };
        let version: SharedString = match (&m.version, &m.update) {
            (Some(v), Some(u)) => format!("{v} → {}", u.version_number).into(),
            (Some(v), None) => v.clone().into(),
            (None, _) => "—".into(),
        };
        let path = m.path.clone();
        let path2 = m.path.clone();
        div()
            .id(("mod-row", index))
            .flex()
            .items_center()
            .h(px(52.))
            .px(px(14.))
            .border_b_1()
            .border_color(c.border)
            .when(selected, |d| d.bg(c.accent_soft))
            .when(!selected, |d| d.hover(move |s| s.bg(c.surface2)))
            .child(div().w(px(COL_CHECK)).child(Checkbox::new(("mod-check", index)).checked(selected).on_click(
                move |checked, _, cx| {
                    let checked = *checked;
                    entity.update(cx, |this, cx| {
                        if checked {
                            this.selected_mods.insert(index);
                        } else {
                            this.selected_mods.remove(&index);
                        }
                        cx.notify();
                    })
                },
            )))
            .child(div().w(px(COL_TOGGLE)).child(
                toggle_switch(("mod-toggle", index)).checked(m.enabled).disabled(locked).on_click(move |on, _, cx| {
                    let on = *on;
                    entity2.update(cx, |this, cx| this.set_mods_enabled(&[index], on, cx))
                }),
            ))
            .child(
                div().flex().flex_1().min_w_0().items_center().gap(px(10.)).child(content_icon(m, image, dim)).child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if dim { c.subtle } else { c.text })
                                .child(m.name.clone()),
                        )
                        .child(div().truncate().text_size(px(12.)).text_color(c.subtle).child(match &m.author {
                            Some(a) => SharedString::from(a.clone()),
                            None if m.path.is_some() => SharedString::from(m.file_name.clone()),
                            None => t(cx, "content-local-file"),
                        })),
                ),
            )
            .child(
                div()
                    .w(px(COL_VERSION))
                    .pr(px(8.))
                    .truncate()
                    .text_color(if dim { c.subtle } else { c.text })
                    .child(version),
            )
            .child(div().w(px(COL_SOURCE)).flex().child(tag(src_label, Some(src_icon), c.muted, c.surface2)))
            .child(div().w(px(COL_STATUS)).flex().child(status))
            .child(
                div()
                    .w(px(COL_ACTIONS))
                    .flex()
                    .justify_end()
                    .gap(px(2.))
                    .child(icon_button(("mod-folder", index), IconName::FolderSearch, 28., false, cx).on_click(
                        move |_, _, cx| {
                            if let Some(p) = &path {
                                cx.reveal_path(p);
                            }
                        },
                    ))
                    .child(
                        icon_button(("mod-remove", index), IconName::Trash, 28., false, cx)
                            .when(!locked && path2.is_some(), |b| {
                                b.on_click(click(cx, move |this, _, cx| this.remove_mods(&[index], cx)))
                            }),
                    ),
            )
            .into_any_element()
    }

    /// Floating batch bar for the selected mods (rendered over the content area).
    pub fn render_batch_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let on_content = matches!(self.history.current, Route::Instance { tab: InstanceTab::Content, .. });
        if !on_content || self.selected_mods.is_empty() {
            return None;
        }
        let c = colors(cx);
        let action = |id: &'static str, glyph: IconName, label: SharedString, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(32.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |s| s.bg(c.surface3))
                .child(icon(glyph, 15., c.text))
                .child(label)
                .on_click(click(cx, move |this, _, cx| this.batch_action(id, cx)))
        };
        let any_disabled = {
            let mods = self.current_mods(cx);
            self.selected_mods.iter().any(|i| mods.get(*i).is_some_and(|m| !m.enabled))
        };
        Some(
            div()
                .absolute()
                .bottom(px(24.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("batch-bar")
                        .occlude()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .h(px(48.))
                        .px(px(14.))
                        .rounded(px(12.))
                        .bg(c.surface2)
                        .border_1()
                        .border_color(c.border_strong)
                        .child(
                            div()
                                .pr(px(10.))
                                .mr(px(4.))
                                .border_r_1()
                                .border_color(c.border_strong)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(ta(
                                    cx,
                                    "batch-selected",
                                    crate::args![("count", self.selected_mods.len() as i64)],
                                )),
                        )
                        .child(action("batch-update", IconName::Download, t(cx, "batch-update"), cx))
                        .child(if any_disabled {
                            action("batch-enable", IconName::Power, t(cx, "batch-enable"), cx)
                        } else {
                            action("batch-disable", IconName::Power, t(cx, "batch-disable"), cx)
                        })
                        .child(action("batch-remove", IconName::Trash, t(cx, "batch-remove"), cx))
                        .child(div().pl(px(8.)).text_size(px(12.)).text_color(c.subtle).child(t(cx, "batch-esc-hint"))),
                )
                .into_any_element(),
        )
    }

    fn batch_action(&mut self, id: &str, cx: &mut Context<Self>) {
        let selected: Vec<usize> = self.selected_mods.iter().copied().collect();
        match id {
            "batch-disable" => self.set_mods_enabled(&selected, false, cx),
            "batch-enable" => self.set_mods_enabled(&selected, true, cx),
            "batch-update" => self.update_mods(&selected, cx),
            "batch-remove" => self.remove_mods(&selected, cx),
            _ => {}
        }
        self.selected_mods.clear();
        cx.notify();
    }

    /// Enables/disables files (renames `X` ↔ `X.disabled`), then reloads.
    fn set_mods_enabled(&mut self, indexes: &[usize], on: bool, cx: &mut Context<Self>) {
        let Some(inst) = self.current_instance(cx) else { return };
        let mods = self.current_mods(cx);
        let Some(dir) = inst.dir.clone() else {
            // Mock: flip in memory.
            if let Some(st) = self.content_state(cx) {
                let Some(kind) = disk_kind(self.content_kind) else { return };
                st.update(cx, |s, cx| {
                    if let Some(list) = s.items.get_mut(&kind) {
                        for i in indexes {
                            if let Some(m) = list.get_mut(*i) {
                                m.enabled = on;
                            }
                        }
                    }
                    cx.notify();
                });
            }
            return;
        };
        let paths: Vec<PathBuf> = indexes
            .iter()
            .filter_map(|i| mods.get(*i))
            .filter(|m| m.enabled != on)
            .filter_map(|m| m.path.clone())
            .collect();
        let task = crate::rt::spawn_blocking(cx, move || {
            for p in paths {
                svc::set_enabled(&dir, &p, on)?;
            }
            Ok::<(), hermes_instance::InstanceError>(())
        });
        let id = inst.id.clone();
        cx.spawn(async move |_, cx| {
            let result = task.await;
            cx.update(|cx| {
                if let Ok(Err(e)) = result {
                    let err = user_error(&e);
                    AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                }
                content_changed(&id, cx);
            });
        })
        .detach();
    }

    /// Moves files to the trash with a 10 s "Undo".
    fn remove_mods(&mut self, indexes: &[usize], cx: &mut Context<Self>) {
        let Some(inst) = self.current_instance(cx) else { return };
        let Some(dir) = inst.dir.clone() else { return };
        let mods = self.current_mods(cx);
        let paths: Vec<PathBuf> = indexes.iter().filter_map(|i| mods.get(*i)).filter_map(|m| m.path.clone()).collect();
        let count = paths.len();
        let trash = Services::get(cx).repo.trash();
        let task = crate::rt::spawn_blocking(cx, move || {
            let mut moved = Vec::new();
            for p in paths {
                let to = svc::remove(&dir, &trash, &p)?;
                moved.push((to, p));
            }
            Ok::<_, hermes_instance::InstanceError>(moved)
        });
        let id = inst.id.clone();
        cx.spawn(async move |_, cx| {
            let result = task.await;
            cx.update(|cx| {
                match result {
                    Ok(Ok(moved)) => {
                        let id = id.clone();
                        let undo = ToastAction {
                            label: Message::new("action-undo"),
                            run: std::rc::Rc::new(move |cx: &mut App| {
                                let moved = moved.clone();
                                let id = id.clone();
                                let task = crate::rt::spawn_blocking(cx, move || {
                                    for (from, to) in moved {
                                        if let Err(e) = std::fs::rename(&from, &to) {
                                            tracing::warn!("undo remove failed for {}: {e}", to.display());
                                        }
                                    }
                                });
                                cx.spawn(async move |cx| {
                                    let _ = task.await;
                                    cx.update(|cx| content_changed(&id, cx));
                                })
                                .detach();
                            }),
                        };
                        AppModels::get(cx).toasts.update(cx, |t, cx| {
                            t.push(
                                ToastKind::Info,
                                Message::new("toast-content-removed").arg("count", count as u64),
                                Some(undo),
                                cx,
                            )
                        });
                    }
                    Ok(Err(e)) => {
                        let err = user_error(&e);
                        AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                    }
                    Err(e) => tracing::warn!("remove task failed: {e}"),
                }
                content_changed(&id, cx);
            });
        })
        .detach();
    }

    /// Modrinth lookup by SHA-1 + update check, as a job.
    fn check_content_updates(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        let Some(inst) = AppModels::get(cx).instances.read(cx).get(instance_id).cloned() else { return };
        let Some(st) = self.content_state(cx) else { return };
        if inst.dir.is_none() {
            return;
        }
        let sha1s: Vec<String> = st.read(cx).items.values().flatten().filter_map(|m| m.sha1.clone()).collect();
        let modrinth = Services::get(cx).modrinth.clone();
        let loader: LoaderKind = inst.loader;
        let version = inst.mc_version.clone();
        let dir = inst.dir.clone();
        let weak = st.downgrade();
        AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(
                    JobKind::UpdateContent,
                    Message::new("job-check-updates").arg("name", inst.name.clone()),
                )
                .shared_instance(inst.id.clone()),
                move |ctx| {
                    let modrinth = modrinth.clone();
                    let sha1s = sha1s.clone();
                    let version = version.clone();
                    let dir = dir.clone();
                    async move {
                        ctx.stage(hermes_core::Stage::ScanningContent);
                        let report = svc::check_updates(&modrinth, sha1s, loader, version).await?;
                        if let Some(d) = dir
                            && let Err(e) = svc::record_sources(&d, &report.sources)
                        {
                            tracing::warn!("could not record sources: {e}");
                        }
                        Ok(report)
                    }
                },
                move |report: UpdateReport, cx| {
                    let n = report.updates.len();
                    let _ = weak.update(cx, |s, cx| s.apply_report(report, cx));
                    AppModels::get(cx).toasts.update(cx, |t, cx| {
                        t.push(ToastKind::Success, Message::new("toast-updates-found").arg("count", n as u64), None, cx)
                    });
                },
                cx,
            );
        });
    }

    /// Downloads updates for the given rows (one job per file).
    fn update_mods(&mut self, indexes: &[usize], cx: &mut Context<Self>) {
        let Some(inst) = self.current_instance(cx) else { return };
        let Some(dir) = inst.dir.clone() else { return };
        let mods = self.current_mods(cx);
        let services = Services::get(cx);
        let downloader = services.downloader.clone();
        let trash = services.repo.trash();
        for m in indexes.iter().filter_map(|i| mods.get(*i)) {
            let (Some(update), Some(path)) = (m.update.clone(), m.path.clone()) else { continue };
            let downloader = downloader.clone();
            let trash = trash.clone();
            let dir = dir.clone();
            AppModels::get(cx).jobs.update(cx, |jobs, cx| {
                jobs.submit(
                    JobRequest::new(
                        JobKind::UpdateContent,
                        Message::new("job-update-content").arg("name", format!("{} {}", m.name, update.version_number)),
                    )
                    .instance(inst.id.clone()),
                    move |ctx| {
                        let downloader = downloader.clone();
                        let (dir, trash, path, update) = (dir.clone(), trash.clone(), path.clone(), update.clone());
                        async move {
                            ctx.stage(hermes_core::Stage::DownloadingContent);
                            svc::apply_update(&downloader, dir, trash, path, update, ctx.cancel.clone()).await
                        }
                    },
                    // The job's end bumps the content revision (`JobEvent::ContentChanged`).
                    |_: PathBuf, _| {},
                    cx,
                );
            });
        }
    }

    /// "Add file": pick files and copy them into the folder of the visible kind.
    fn add_content_files(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        let Some(inst) = AppModels::get(cx).instances.read(cx).get(instance_id).cloned() else { return };
        let Some(game) = inst.game_dir() else { return };
        let Some(kind) = disk_kind(self.content_kind) else { return };
        let folder = game.join(kind.folder());
        let rx =
            cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        let id = inst.id.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let copy = cx.update(|cx| {
                crate::rt::spawn_blocking(cx, move || -> std::io::Result<usize> {
                    std::fs::create_dir_all(&folder)?;
                    let mut n = 0;
                    for p in paths {
                        let Some(name) = p.file_name() else { continue };
                        let lower = name.to_string_lossy().to_lowercase();
                        if !(lower.ends_with(".jar") || lower.ends_with(".zip")) {
                            continue;
                        }
                        std::fs::copy(&p, folder.join(name))?;
                        n += 1;
                    }
                    Ok(n)
                })
            });
            let result = copy.await;
            cx.update(|cx| {
                if let Ok(Err(e)) = result {
                    tracing::warn!("could not add files: {e}");
                    let err = crate::services::errors::internal_error(e);
                    AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                }
                content_changed(&id, cx);
            });
        })
        .detach();
    }
}

/// Shown on the Content tab while the game runs: installing still works, but takes effect later.
fn running_content_banner(cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .gap(px(10.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(10.))
        .bg(c.surface2)
        .border_1()
        .border_color(c.border)
        .child(div().flex_none().pt(px(2.)).child(icon(IconName::Info, 15., c.muted)))
        .child(
            // `min_w_0` lets the text shrink below its unwrapped width so it wraps inside the card.
            div().flex_1().min_w_0().whitespace_normal().text_color(c.muted).child(t(cx, "content-running-hint")),
        )
        .into_any_element()
}

/// Localized size (MB) of a content file.
/// Row icon: the real project/file icon when loaded, else the colored glyph placeholder.
fn content_icon(m: &ModVm, image: Option<Arc<Image>>, dim: bool) -> AnyElement {
    let frame = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(32.))
        .rounded(px(8.))
        .overflow_hidden()
        .when(dim, |d| d.opacity(0.5));
    match image {
        Some(image) => frame.child(img(image).size(px(32.)).object_fit(ObjectFit::Cover)).into_any_element(),
        None => frame.bg(hsla(m.color)).child(icon(m.glyph, 16., gpui_kit::white())).into_any_element(),
    }
}

pub fn size_text(bytes: u64, cx: &App) -> String {
    format!("{} MB", cx.global::<I18n>().number(bytes as f64 / 1_048_576.0, 1))
}
