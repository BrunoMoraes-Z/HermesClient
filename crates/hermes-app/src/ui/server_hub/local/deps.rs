//! Dependencies of the plugins/mods of a local server (Plugins/Mods tab).
//!
//! Installing from the search first resolves the picked project with its dependencies
//! ([`hermes_local_servers::deps::resolve`]: Modrinth, Hangar or CurseForge, filtered for the
//! server's loaders and Minecraft version, skipping what is installed). When the plan has
//! dependencies, optional dependencies or warnings, a confirmation lists them ("X + N
//! dependencies: Y, Z", optional ones as checkboxes, off by default; unavailable, incompatible,
//! external and manual-download ones as warnings with their page). The whole plan is then
//! downloaded hash verified and added like any other jar (staged while the server runs).
//!
//! "Install missing dependencies" does the same for the required dependencies of installed jars
//! that nothing installed provides (`plugin.yml` `depend`, mod metadata `depends`), looked up on
//! the platforms by name ([`hermes_local_servers::deps::resolve_missing`]).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, div, px,
};
use hermes_core::Message;
use hermes_core::deps::DepRef;
use hermes_core::jobs::JobKind;
use hermes_local_servers::content::MissingDependency;
use hermes_local_servers::deps::{self as ldeps, InstalledServerContent, ServerPlan, ServerTarget};
use hermes_local_servers::sources::{ContentHit, ContentVersion, Source};

use super::LocalServerHandle;
use super::plugins::{ContentOp, PluginsState, SourceEntry, content_sources, folder_type, source_cell, tile_color};
use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::{AppModels, JobRequest, ToastKind, user_error};
use crate::theme::colors;
use crate::ui::server_hub::{btn, btn_disabled, icon_btn};
use crate::ui::widgets::{ButtonKind, icon, keycap, tag};

// ---------------------------------------------------------------------------
// View model (pure, unit tested)

/// The confirmation shown before installing a plan.
#[derive(Debug, Clone, Default)]
pub struct DepConfirm {
    /// Title of the picked project (`None`: "Install missing dependencies").
    pub root: Option<String>,
    /// Search hit id of the picked project (the search marks it installed).
    pub root_key: Option<String>,
    /// One plan per platform (the picked project's platform, or every platform where missing
    /// dependencies were found).
    pub plans: Vec<(Source, ServerPlan)>,
    /// Missing dependencies found on no platform.
    pub not_found: Vec<String>,
    /// Optional dependencies the user ticked ([`optional_key`]).
    pub selected: BTreeSet<String>,
    /// `Paper 1.21.4` (warnings).
    pub target_label: String,
    /// The install job runs.
    pub busy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Target,
    Dependency,
}

/// A file the plan downloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedItem {
    pub source: Source,
    pub title: String,
    pub version: String,
    pub role: Role,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionalItem {
    pub key: String,
    pub source: Source,
    pub project_id: String,
    pub title: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DepWarning {
    /// Required, but no version fits the server.
    Unavailable(String),
    /// Installed and declared incompatible.
    Incompatible(String),
    /// Hosted outside the platform (Hangar `externalUrl`).
    External { name: String, url: String, required: bool },
    /// A missing dependency found on no platform.
    NotFound(String),
    /// Third-party downloads disabled by the author (CurseForge): the file page.
    Manual { name: String, url: String },
    /// The walk stopped at the cap.
    Truncated,
}

/// Key of an optional dependency in [`DepConfirm::selected`].
pub fn optional_key(source: Source, project_id: &str) -> String {
    format!("{source:?}:{project_id}")
}

impl DepConfirm {
    pub fn for_target(hit: &ContentHit, plan: ServerPlan, target_label: String) -> Self {
        Self {
            root: Some(hit.title.clone()),
            root_key: Some(hit.id.clone()),
            plans: vec![(hit.source, plan)],
            target_label,
            ..Self::default()
        }
    }

    pub fn for_missing(plan: ldeps::MissingPlan, target_label: String) -> Self {
        Self { plans: plan.plans, not_found: plan.not_found, target_label, ..Self::default() }
    }

    fn title(&self, source: Source, id: &str) -> String {
        self.plans.iter().find(|(s, _)| *s == source).map(|(_, p)| p.title(id)).unwrap_or_else(|| id.to_owned())
    }

    /// Files to download, the picked project first.
    pub fn items(&self) -> Vec<PlannedItem> {
        let mut out = Vec::new();
        for (pi, (source, plan)) in self.plans.iter().enumerate() {
            for (vi, v) in plan.versions.iter().enumerate() {
                if v.manual_download {
                    continue;
                }
                let role = if self.root.is_some() && pi == 0 && vi == 0 { Role::Target } else { Role::Dependency };
                out.push(PlannedItem {
                    source: *source,
                    title: plan.title(&v.project_id),
                    version: v.version_number.clone(),
                    role,
                });
            }
        }
        out
    }

    /// Titles of the dependencies that will be downloaded.
    pub fn dependency_titles(&self) -> Vec<String> {
        self.items().into_iter().filter(|i| i.role == Role::Dependency).map(|i| i.title).collect()
    }

    pub fn optional(&self) -> Vec<OptionalItem> {
        let mut out: Vec<OptionalItem> = Vec::new();
        for (source, plan) in &self.plans {
            for id in &plan.optional {
                let key = optional_key(*source, id);
                if out.iter().any(|o| o.key == key) {
                    continue;
                }
                out.push(OptionalItem {
                    selected: self.selected.contains(&key),
                    key,
                    source: *source,
                    project_id: id.clone(),
                    title: plan.title(id),
                });
            }
        }
        out
    }

    pub fn warnings(&self) -> Vec<DepWarning> {
        let mut out = Vec::new();
        for (source, plan) in &self.plans {
            out.extend(plan.unavailable.iter().map(|id| DepWarning::Unavailable(self.title(*source, id))));
            out.extend(plan.incompatible.iter().map(|id| DepWarning::Incompatible(self.title(*source, id))));
            out.extend(plan.external.iter().map(|e| DepWarning::External {
                name: e.name.clone(),
                url: e.url.clone(),
                required: e.required,
            }));
            out.extend(
                plan.versions
                    .iter()
                    .filter(|v| v.manual_download)
                    .map(|v| DepWarning::Manual { name: plan.title(&v.project_id), url: v.url.clone() }),
            );
            if plan.truncated {
                out.push(DepWarning::Truncated);
            }
        }
        out.extend(self.not_found.iter().cloned().map(DepWarning::NotFound));
        out
    }

    /// Installing the picked project alone (nothing else to show) skips the confirmation.
    pub fn needs_confirmation(&self) -> bool {
        self.root.is_none()
            || !self.dependency_titles().is_empty()
            || !self.optional().is_empty()
            || !self.warnings().is_empty()
    }

    pub fn toggle(&mut self, key: &str) {
        if !self.selected.remove(key) {
            self.selected.insert(key.to_owned());
        }
    }

    /// Files the Install button downloads (ticked optional ones counted once each).
    pub fn file_count(&self) -> usize {
        self.items().len() + self.selected.len()
    }

    /// `X + N dependencies: Y, Z` (or the missing dependencies).
    pub fn summary(&self) -> Message {
        let deps = self.dependency_titles();
        let id = if self.root.is_some() { "local-deps-summary" } else { "local-deps-summary-missing" };
        Message::new(id)
            .arg("name", self.root.clone().unwrap_or_default())
            .arg("count", deps.len() as u64)
            .arg("list", deps.join(", "))
    }

    /// Ticked optional dependencies, per platform.
    pub fn selected_roots(&self) -> Vec<(Source, Vec<DepRef>)> {
        let mut out: Vec<(Source, Vec<DepRef>)> = Vec::new();
        for o in self.optional().into_iter().filter(|o| o.selected) {
            match out.iter_mut().find(|(s, _)| *s == o.source) {
                Some((_, v)) => v.push(DepRef::project(o.project_id)),
                None => out.push((o.source, vec![DepRef::project(o.project_id)])),
            }
        }
        out
    }

    /// Every version of the plans with its title.
    pub fn versions(&self) -> Vec<(ContentVersion, String)> {
        self.plans
            .iter()
            .flat_map(|(_, p)| p.versions.iter().map(move |v| (v.clone(), p.title(&v.project_id))))
            .collect()
    }
}

/// End-of-install toast text: the picked project + its dependencies, or the missing ones.
pub fn installed_message(root: Option<&str>, installed: &[String]) -> Message {
    match root {
        Some(r) => {
            let deps: Vec<&String> = installed.iter().filter(|t| t.as_str() != r).collect();
            Message::new("local-deps-toast-installed")
                .arg("name", r)
                .arg("count", deps.len() as u64)
                .arg("list", deps.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))
        }
        None => Message::new("local-deps-toast-missing")
            .arg("count", installed.len() as u64)
            .arg("list", installed.join(", ")),
    }
}

/// Platform of the jar that needs each missing dependency (searched there first).
pub fn preferred_sources(st: &PluginsState) -> HashMap<String, Source> {
    st.missing
        .iter()
        .filter_map(|m| {
            let by = m.needed_by.first()?;
            let jar = st.jars.iter().find(|j| &j.jar.display_name() == by)?;
            Some((m.name.clone(), st.index.get(&jar.jar.file_name)?.source))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Jobs

fn target_of(st: &PluginsState) -> (ServerTarget, String) {
    let label = format!("{} {}", st.kind.display_name(), st.game);
    (ServerTarget { kind: st.kind, game: st.game.clone(), ty: folder_type(st.folder) }, label)
}

fn recorded(st: &PluginsState) -> Vec<(Source, String)> {
    st.index.entries.iter().map(|e| (e.source, e.project_id.clone())).collect()
}

#[allow(clippy::result_large_err)] // the job error type
async fn scan(
    dir: PathBuf,
    folder: hermes_local_servers::content::ContentFolder,
    recorded: Vec<(Source, String)>,
) -> Result<InstalledServerContent, hermes_core::jobs::UserFacingError> {
    tokio::task::spawn_blocking(move || InstalledServerContent::scan(&dir, folder, recorded))
        .await
        .map_err(crate::services::errors::internal_error)?
        .map_err(|e| user_error(&e))
}

fn clear_spinner(st: &Entity<PluginsState>, key: Option<&str>, cx: &mut App) {
    let Some(search) = st.read(cx).search.clone() else { return };
    search.update(cx, |s, cx| {
        if let Some(k) = key {
            s.installing.retain(|x| !x.ends_with(&format!(":{k}")));
        }
        cx.notify();
    });
}

/// Search → Install: resolves the picked project with its dependencies, then confirms (when
/// there is anything to confirm) or installs right away.
pub fn start_install(st: &Entity<PluginsState>, server: &LocalServerHandle, hit: ContentHit, cx: &mut App) {
    let (target, label) = target_of(st.read(cx));
    if server.mock(cx) {
        st.update(cx, |s, cx| {
            s.deps = Some(mock_confirm(Some(&hit.title), &label));
            cx.notify();
        });
        clear_spinner(st, Some(&hit.id), cx);
        return;
    }
    let folder = st.read(cx).folder;
    let rec = recorded(st.read(cx));
    let dir = server.dir(cx);
    let src = content_sources(cx);
    let title = Message::new("local-deps-job-resolve").arg("name", hit.title.clone());
    let (st2, server2, hit2) = (st.clone(), server.clone(), hit.clone());
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::UpdateContent, title).instance(server.id.to_string()),
            move |_ctx| {
                let (src, target, dir, rec, hit) = (src.clone(), target.clone(), dir.clone(), rec.clone(), hit.clone());
                async move {
                    let installed = scan(dir, folder, rec).await?;
                    let id = if hit.source == Source::Hangar { hit.slug.clone() } else { hit.id.clone() };
                    let mut plan = ldeps::resolve(&src, hit.source, &target, &[DepRef::project(id)], true, &installed)
                        .await
                        .map_err(|e| user_error(&e))?;
                    if let Some(v) = plan.versions.first() {
                        plan.titles.insert(v.project_id.clone(), hit.title.clone());
                    }
                    Ok(plan)
                }
            },
            move |plan: ServerPlan, cx| {
                let confirm = DepConfirm::for_target(&hit2, plan, label.clone());
                clear_spinner(&st2, Some(&hit2.id), cx);
                if confirm.needs_confirmation() {
                    st2.update(cx, |s, cx| {
                        s.deps = Some(confirm);
                        cx.notify();
                    });
                } else {
                    run_install(&st2, &server2, confirm, cx);
                }
            },
            cx,
        );
    });
}

/// "Install missing dependencies": finds them on the platforms and opens the confirmation.
pub fn start_missing(st: &Entity<PluginsState>, server: &LocalServerHandle, cx: &mut App) {
    let (target, label) = target_of(st.read(cx));
    if server.mock(cx) {
        st.update(cx, |s, cx| {
            s.deps = Some(mock_confirm(None, &label));
            cx.notify();
        });
        return;
    }
    let s = st.read(cx);
    let (folder, missing, preferred, rec) = (s.folder, s.missing.clone(), preferred_sources(s), recorded(s));
    if missing.is_empty() || s.deps_busy {
        return;
    }
    let dir = server.dir(cx);
    let src = content_sources(cx);
    st.update(cx, |s, cx| {
        s.deps_busy = true;
        cx.notify();
    });
    let st2 = st.clone();
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::UpdateContent, Message::new("local-deps-job-missing"))
                .instance(server.id.to_string()),
            move |_ctx| {
                let (src, target, dir, rec, missing, preferred) =
                    (src.clone(), target.clone(), dir.clone(), rec.clone(), missing.clone(), preferred.clone());
                async move {
                    let installed = scan(dir, folder, rec).await?;
                    ldeps::resolve_missing(&src, &target, &missing, &preferred, &installed)
                        .await
                        .map_err(|e| user_error(&e))
                }
            },
            move |plan: ldeps::MissingPlan, cx| {
                st2.update(cx, |s, cx| {
                    s.deps_busy = false;
                    s.deps = Some(DepConfirm::for_missing(plan.clone(), label.clone()));
                    cx.notify();
                });
            },
            cx,
        );
    });
    // The job reports failures; let the button work again.
    let st3 = st.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(std::time::Duration::from_secs(90)).await;
        cx.update(|cx| {
            st3.update(cx, |s, cx| {
                s.deps_busy = false;
                cx.notify();
            })
        });
    })
    .detach();
}

/// What the install job did.
#[derive(Debug, Clone, Default)]
struct InstallOutput {
    files: Vec<(ContentVersion, PathBuf, String)>,
    manual: Vec<(String, String)>,
}

/// Downloads the plan (+ the ticked optional dependencies, resolved with their own
/// dependencies) and adds every jar (staged while the server runs).
pub fn run_install(st: &Entity<PluginsState>, server: &LocalServerHandle, confirm: DepConfirm, cx: &mut App) {
    let root = confirm.root.clone();
    let root_key = confirm.root_key.clone();
    if server.mock(cx) {
        let names: Vec<String> = confirm.items().into_iter().map(|i| i.title).collect();
        finish(st, server, root.as_deref(), root_key.as_deref(), InstallOutput::default(), &names, cx);
        return;
    }
    st.update(cx, |s, cx| {
        if let Some(d) = s.deps.as_mut() {
            d.busy = true;
        }
        cx.notify();
    });
    let (target, _) = target_of(st.read(cx));
    let folder = st.read(cx).folder;
    let rec = recorded(st.read(cx));
    let dir = server.dir(cx);
    let staging = dir.join(hermes_local_servers::server::HERMES_DIR).join("downloads");
    let src = content_sources(cx);
    let downloader = crate::services::Services::get(cx).downloader.clone();
    let name = root.clone().unwrap_or_else(|| t(cx, "local-deps-title-missing").to_string());
    let title = Message::new("local-content-job-install").arg("name", name);
    let (st2, server2) = (st.clone(), server.clone());
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::UpdateContent, title).instance(server.id.to_string()),
            move |ctx| {
                let (src, downloader, staging, target, dir, rec, confirm) = (
                    src.clone(),
                    downloader.clone(),
                    staging.clone(),
                    target.clone(),
                    dir.clone(),
                    rec.clone(),
                    confirm.clone(),
                );
                async move {
                    let mut versions = confirm.versions();
                    let extra = confirm.selected_roots();
                    if !extra.is_empty() {
                        let planned: Vec<ContentVersion> = versions.iter().map(|(v, _)| v.clone()).collect();
                        let mut installed = scan(dir, folder, rec).await?.with_planned(&planned);
                        for (source, roots) in extra {
                            let plan = ldeps::resolve(&src, source, &target, &roots, false, &installed)
                                .await
                                .map_err(|e| user_error(&e))?;
                            installed = installed.with_planned(&plan.versions);
                            versions.extend(plan.versions.iter().map(|v| (v.clone(), plan.title(&v.project_id))));
                        }
                    }
                    let titles: HashMap<String, String> =
                        versions.iter().map(|(v, t)| (v.version_id.clone(), t.clone())).collect();
                    let list: Vec<ContentVersion> = versions.into_iter().map(|(v, _)| v).collect();
                    let done = ldeps::download_plan(&src, &downloader, &list, &staging, &ctx.cancel)
                        .await
                        .map_err(|e| user_error(&e))?;
                    let name =
                        |v: &ContentVersion| titles.get(&v.version_id).cloned().unwrap_or_else(|| v.name.clone());
                    Ok(InstallOutput {
                        files: done
                            .files
                            .into_iter()
                            .map(|(v, p)| (name(&v), v, p))
                            .map(|(n, v, p)| (v, p, n))
                            .collect(),
                        manual: done.manual.iter().map(|v| (name(v), v.url.clone())).collect(),
                    })
                }
            },
            move |out: InstallOutput, cx| {
                let names: Vec<String> = out.files.iter().map(|(_, _, n)| n.clone()).collect();
                finish(&st2, &server2, root.as_deref(), root_key.as_deref(), out, &names, cx);
            },
            cx,
        );
    });
    // A failed job leaves the dialog usable again.
    let st3 = st.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(std::time::Duration::from_secs(120)).await;
        cx.update(|cx| {
            st3.update(cx, |s, cx| {
                if let Some(d) = s.deps.as_mut() {
                    d.busy = false;
                }
                cx.notify();
            })
        });
    })
    .detach();
}

fn finish(
    st: &Entity<PluginsState>,
    server: &LocalServerHandle,
    root: Option<&str>,
    root_key: Option<&str>,
    out: InstallOutput,
    names: &[String],
    cx: &mut App,
) {
    let server = server.clone();
    st.update(cx, |s, cx| {
        s.deps = None;
        for (v, path, title) in &out.files {
            let entry = SourceEntry {
                file_name: v.file_name.clone(),
                source: v.source,
                project_id: v.project_id.clone(),
                version_id: v.version_id.clone(),
                version_number: v.version_number.clone(),
                title: title.clone(),
                game_versions: v.game_versions.clone(),
            };
            s.change(&server, ContentOp::Add { source: path.clone(), replaces: None, entry: Some(entry) }, cx);
        }
        cx.notify();
    });
    if let (Some(search), Some(key)) = (st.read(cx).search.clone(), root_key) {
        search.update(cx, |s, cx| {
            s.installing.retain(|x| !x.ends_with(&format!(":{key}")));
            if !names.is_empty() {
                s.installed.insert(key.to_owned());
            }
            cx.notify();
        });
    }
    for (_, url) in out.manual.iter().take(3) {
        if url.starts_with("https://") {
            cx.open_url(url);
        }
    }
    let manual: Vec<String> = out.manual.iter().map(|(n, _)| n.clone()).collect();
    AppModels::get(cx).toasts.update(cx, |t, cx| {
        if !names.is_empty() {
            t.push(ToastKind::Success, installed_message(root, names), None, cx);
        }
        if !manual.is_empty() {
            t.push(
                ToastKind::Warning,
                Message::new("local-deps-toast-manual").arg("list", manual.join(", ")),
                None,
                cx,
            );
        }
    });
}

// ---------------------------------------------------------------------------
// Mock data (screenshots)

fn mock_version(source: Source, id: &str, number: &str, manual: bool) -> ContentVersion {
    ContentVersion {
        source,
        project_id: id.into(),
        version_id: format!("{id}-{number}"),
        name: number.into(),
        version_number: number.into(),
        stable: true,
        game_versions: vec!["1.21.4".into()],
        loaders: vec!["paper".into()],
        file_name: format!("{id}-{number}.jar"),
        url: format!("https://modrinth.com/plugin/{id}"),
        size: None,
        sha512: None,
        sha256: None,
        sha1: None,
        required: Vec::new(),
        manual_download: manual,
        dependencies: Vec::new(),
        project_title: None,
        project_slug: None,
    }
}

/// The confirmation of the screenshots: a Modrinth plugin with two dependencies, two optional
/// ones and every kind of warning; or the missing dependencies of the mock plugins.
pub fn mock_confirm(root: Option<&str>, target_label: &str) -> DepConfirm {
    let mut titles: HashMap<String, String> = [
        ("economyshopgui", root.unwrap_or("EconomyShopGUI")),
        ("vault", "Vault"),
        ("placeholderapi", "PlaceholderAPI"),
        ("shopgui-addons", "ShopGUI Addons"),
        ("citizens", "Citizens"),
        ("legacy-economy", "LegacyEconomy"),
        ("chestshop", "ChestShop"),
    ]
    .into_iter()
    .map(|(a, b)| (a.to_owned(), b.to_owned()))
    .collect();
    match root {
        Some(_) => {
            let plan = ServerPlan {
                versions: vec![
                    mock_version(Source::Modrinth, "economyshopgui", "6.11.2", false),
                    mock_version(Source::Modrinth, "vault", "1.7.3", false),
                    mock_version(Source::Modrinth, "placeholderapi", "2.11.6", false),
                ],
                titles: std::mem::take(&mut titles),
                optional: vec!["shopgui-addons".into(), "citizens".into()],
                unavailable: vec!["legacy-economy".into()],
                incompatible: vec!["chestshop".into()],
                external: vec![hermes_core::deps::ExternalDep {
                    name: "ProtocolLib".into(),
                    url: "https://github.com/dmulloy2/ProtocolLib/releases".into(),
                    required: true,
                }],
                ..ServerPlan::default()
            };
            DepConfirm {
                root: root.map(str::to_owned),
                root_key: Some("economyshopgui".into()),
                plans: vec![(Source::Modrinth, plan)],
                target_label: target_label.to_owned(),
                ..DepConfirm::default()
            }
        }
        None => {
            let plan = ServerPlan {
                versions: vec![mock_version(Source::Modrinth, "placeholderapi", "2.11.6", false)],
                titles,
                ..ServerPlan::default()
            };
            DepConfirm {
                plans: vec![(Source::Modrinth, plan)],
                not_found: vec!["ProtocolLib".into()],
                target_label: target_label.to_owned(),
                ..DepConfirm::default()
            }
        }
    }
}

/// Missing dependencies of the mock plugins (banner screenshots).
pub fn mock_missing() -> Vec<MissingDependency> {
    vec![
        MissingDependency { name: "PlaceholderAPI".into(), needed_by: vec!["ChestShop".into()] },
        MissingDependency { name: "ProtocolLib".into(), needed_by: vec!["OldCombat".into()] },
    ]
}

// ---------------------------------------------------------------------------
// Rendering

/// Banner over the installed list: required dependencies nothing installed provides.
pub fn missing_banner(
    st: &Entity<PluginsState>,
    server: &LocalServerHandle,
    cx: &mut Context<HermesApp>,
) -> Option<AnyElement> {
    let c = colors(cx);
    let (missing, busy) = {
        let s = st.read(cx);
        (s.missing.clone(), s.deps_busy)
    };
    if missing.is_empty() {
        return None;
    }
    let list: Vec<String> = missing
        .iter()
        .map(|m| {
            ta(cx, "local-deps-missing-needed", crate::args![("name", m.name.clone()), ("by", m.needed_by.join(", "))])
                .to_string()
        })
        .collect();
    let (st2, srv) = (st.clone(), server.clone());
    let action: AnyElement = if busy {
        btn_disabled("local-deps-missing-busy", Some(IconName::LoaderCircle), t(cx, "local-deps-checking"), cx)
            .into_any_element()
    } else {
        btn(
            "local-deps-missing-install",
            ButtonKind::Secondary,
            Some(IconName::Download),
            t(cx, "local-deps-missing-install"),
            cx,
            move |_, _, cx| start_missing(&st2, &srv, cx),
        )
        .into_any_element()
    };
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(14.))
            .py(px(12.))
            .rounded(px(10.))
            .bg(c.warning_soft)
            .border_1()
            .border_color(c.warning.opacity(0.5))
            .child(icon(IconName::TriangleAlert, 16., c.warning))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                        cx,
                        "local-deps-missing-title",
                        crate::args![("count", missing.len() as i64)],
                    )))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(SharedString::from(list.join(" · ")))),
            )
            .child(action)
            .into_any_element(),
    )
}

fn section(label: SharedString, cx: &App) -> AnyElement {
    let c = colors(cx);
    div()
        .pt(px(6.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c.subtle)
        .child(label)
        .into_any_element()
}

fn warning_text(w: &DepWarning, target: &str, cx: &App) -> SharedString {
    match w {
        DepWarning::Unavailable(n) => {
            ta(cx, "local-deps-warn-unavailable", crate::args![("name", n.clone()), ("target", target.to_owned())])
        }
        DepWarning::Incompatible(n) => ta(cx, "local-deps-warn-incompatible", crate::args![("name", n.clone())]),
        DepWarning::External { name, required: true, .. } => {
            ta(cx, "local-deps-warn-external", crate::args![("name", name.clone())])
        }
        DepWarning::External { name, .. } => {
            ta(cx, "local-deps-warn-external-optional", crate::args![("name", name.clone())])
        }
        DepWarning::NotFound(n) => ta(cx, "local-deps-warn-not-found", crate::args![("name", n.clone())]),
        DepWarning::Manual { name, .. } => ta(cx, "local-deps-warn-manual", crate::args![("name", name.clone())]),
        DepWarning::Truncated => {
            ta(cx, "local-deps-warn-truncated", crate::args![("count", hermes_core::deps::MAX_DEPENDENCIES as i64)])
        }
    }
}

/// The confirmation dialog, when open.
pub fn render_dialog(
    st: &Entity<PluginsState>,
    server: &LocalServerHandle,
    cx: &mut Context<HermesApp>,
) -> Option<AnyElement> {
    let confirm = st.read(cx).deps.clone()?;
    let c = colors(cx);
    let folder = st.read(cx).folder;
    let close = {
        let st = st.clone();
        move |_: &mut HermesApp, _: &mut gpui_kit::Window, cx: &mut Context<HermesApp>| {
            st.update(cx, |s, cx| {
                if s.deps.as_ref().is_some_and(|d| !d.busy) {
                    s.deps = None;
                }
                cx.notify();
            })
        }
    };
    let title = match &confirm.root {
        Some(r) => ta(cx, "local-deps-title", crate::args![("name", r.clone())]),
        None => t(cx, "local-deps-title-missing"),
    };
    let summary = cx.global::<crate::i18n::I18n>().message(&confirm.summary());
    let header = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(20.))
        .py(px(16.))
        .border_b_1()
        .border_color(c.border)
        .child(
            div().flex().items_center().justify_center().size(px(36.)).rounded(px(8.)).bg(c.accent_soft).child(icon(
                IconName::Puzzle,
                18.,
                c.accent,
            )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_size(px(12.)).text_color(c.muted).child(SharedString::from(summary))),
        )
        .child(keycap("Esc", &c))
        .child(icon_btn("local-deps-close", IconName::X, t(cx, "local-close"), cx, close.clone()));

    let mut body: Vec<AnyElement> = Vec::new();
    let items = confirm.items();
    if !items.is_empty() {
        body.push(section(t(cx, "local-deps-section-install"), cx));
        for (i, it) in items.iter().enumerate() {
            let role =
                t(cx, if it.role == Role::Target { "local-deps-role-target" } else { "local-deps-role-dependency" });
            body.push(
                div()
                    .id(("local-deps-item", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(6.))
                    .child(crate::ui::server_hub::tile(IconName::Puzzle, 28., c.accent_fg, tile_color(&it.title, &c)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(SharedString::from(it.title.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c.subtle)
                                    .child(SharedString::from(it.version.clone())),
                            ),
                    )
                    .child(div().w(px(96.)).child(source_cell(Some(it.source), cx)))
                    .child(div().w(px(96.)).flex().justify_end().child(if it.role == Role::Target {
                        tag(role, Some(IconName::Check), c.accent, c.accent_soft).h(px(20.))
                    } else {
                        tag(role, Some(IconName::Link), c.muted, c.surface2).h(px(20.))
                    }))
                    .into_any_element(),
            );
        }
    }
    let optional = confirm.optional();
    if !optional.is_empty() {
        body.push(section(t(cx, "local-deps-section-optional"), cx));
        for (i, o) in optional.iter().enumerate() {
            let (st_o, key) = (st.clone(), o.key.clone());
            body.push(
                crate::ui::kit::checkbox(
                    ("local-deps-optional", i),
                    SharedString::from(o.title.clone()),
                    o.selected,
                    Some(SharedString::from(super::plugins::source_label(o.source))),
                    cx,
                    move |_, _, _, cx| {
                        st_o.update(cx, |s, cx| {
                            if let Some(d) = s.deps.as_mut()
                                && !d.busy
                            {
                                d.toggle(&key);
                            }
                            cx.notify();
                        })
                    },
                )
                .into_any_element(),
            );
        }
        body.push(
            div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-deps-optional-hint")).into_any_element(),
        );
    }
    let warnings = confirm.warnings();
    if !warnings.is_empty() {
        body.push(section(t(cx, "local-deps-section-warnings"), cx));
        for (i, w) in warnings.iter().enumerate() {
            let link = match w {
                DepWarning::External { url, .. } | DepWarning::Manual { url, .. } if url.starts_with("https://") => {
                    Some(url.clone())
                }
                _ => None,
            };
            let danger = matches!(w, DepWarning::Incompatible(_));
            body.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(if danger { c.danger_soft } else { c.warning_soft })
                    .child(icon(
                        if danger { IconName::CircleX } else { IconName::TriangleAlert },
                        14.,
                        if danger { c.danger } else { c.warning },
                    ))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).child(warning_text(
                        w,
                        &confirm.target_label,
                        cx,
                    )))
                    .when_some(link, |d, url| {
                        d.child(btn(
                            ("local-deps-open", i),
                            ButtonKind::Ghost,
                            Some(IconName::ExternalLink),
                            t(cx, "local-deps-open-page"),
                            cx,
                            move |_, _, cx| cx.open_url(&url),
                        ))
                    })
                    .into_any_element(),
            );
        }
    }

    let count = confirm.file_count();
    let (st_ok, srv_ok, confirm_ok) = (st.clone(), server.clone(), confirm.clone());
    let install: AnyElement = if confirm.busy {
        btn_disabled("local-deps-busy", Some(IconName::LoaderCircle), t(cx, "local-search-installing"), cx)
            .into_any_element()
    } else if count == 0 {
        btn_disabled(
            "local-deps-none",
            Some(IconName::Download),
            ta(cx, "local-deps-install", crate::args![("count", 0i64)]),
            cx,
        )
        .into_any_element()
    } else {
        btn(
            "local-deps-install",
            ButtonKind::Primary,
            Some(IconName::Download),
            ta(cx, "local-deps-install", crate::args![("count", count as i64)]),
            cx,
            move |_, _, cx| run_install(&st_ok, &srv_ok, confirm_ok.clone(), cx),
        )
        .into_any_element()
    };
    let dest = format!("{}\\", folder.dir_name());
    let footer = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .px(px(20.))
        .py(px(14.))
        .border_t_1()
        .border_color(c.border)
        .child(div().flex_1().min_w_0().text_size(px(11.)).text_color(c.subtle).child(ta(
            cx,
            "local-deps-hint",
            crate::args![("dest", dest)],
        )))
        .child(btn("local-deps-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), cx, close.clone()))
        .child(install);
    let content = div()
        .flex()
        .flex_col()
        .max_h(px(640.))
        .child(header)
        .child(
            div()
                .id("local-deps-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap(px(4.))
                .px(px(20.))
                .py(px(12.))
                .overflow_y_scroll()
                .children(body),
        )
        .child(footer);
    Some(crate::ui::kit::modal("local-deps-modal", 620., content, cx, close))
}

#[cfg(test)]
mod tests {
    use hermes_core::deps::ExternalDep;

    use super::*;

    fn v(id: &str, manual: bool) -> ContentVersion {
        mock_version(Source::Modrinth, id, "1.0", manual)
    }

    fn plan(ids: &[&str]) -> ServerPlan {
        ServerPlan {
            versions: ids.iter().map(|i| v(i, false)).collect(),
            titles: ids.iter().map(|i| ((*i).to_owned(), i.to_uppercase())).collect(),
            ..ServerPlan::default()
        }
    }

    fn hit(id: &str) -> ContentHit {
        ContentHit {
            source: Source::Modrinth,
            id: id.into(),
            slug: id.into(),
            title: id.to_uppercase(),
            author: String::new(),
            description: String::new(),
            icon_url: None,
            downloads: 0,
            page_url: String::new(),
        }
    }

    #[test]
    fn confirmation_summarises_the_plan() {
        let mut p = plan(&["shop", "vault", "papi"]);
        p.optional = vec!["cit".into()];
        p.titles.insert("cit".into(), "Citizens".into());
        p.unavailable = vec!["old".into()];
        p.incompatible = vec!["rival".into()];
        p.external = vec![ExternalDep { name: "ProtocolLib".into(), url: "https://x".into(), required: true }];
        p.versions.push(v("blocked", true));
        let mut c = DepConfirm::for_target(&hit("shop"), p, "Paper 1.21.4".into());
        assert_eq!(c.dependency_titles(), ["VAULT", "PAPI"]);
        assert_eq!(c.items()[0].role, Role::Target);
        let s = c.summary();
        assert_eq!(s.id, "local-deps-summary");
        assert_eq!(c.file_count(), 3, "manual downloads are not counted");
        assert!(c.needs_confirmation());
        let opt = c.optional();
        assert_eq!(opt.len(), 1);
        assert!(!opt[0].selected, "optional dependencies are off by default");
        c.toggle(&opt[0].key);
        assert!(c.optional()[0].selected);
        assert_eq!(c.file_count(), 4);
        assert_eq!(c.selected_roots(), vec![(Source::Modrinth, vec![DepRef::project("cit")])]);
        c.toggle(&opt[0].key);
        assert!(c.selected_roots().is_empty());
        assert_eq!(
            c.warnings(),
            vec![
                DepWarning::Unavailable("old".into()),
                DepWarning::Incompatible("rival".into()),
                DepWarning::External { name: "ProtocolLib".into(), url: "https://x".into(), required: true },
                DepWarning::Manual { name: "blocked".into(), url: "https://modrinth.com/plugin/blocked".into() },
            ]
        );
    }

    #[test]
    fn a_lone_project_installs_without_asking() {
        let c = DepConfirm::for_target(&hit("solo"), plan(&["solo"]), String::new());
        assert!(!c.needs_confirmation());
        assert!(c.dependency_titles().is_empty());
        assert_eq!(c.file_count(), 1);
    }

    #[test]
    fn missing_dependencies_confirmation() {
        let missing = ldeps::MissingPlan {
            plans: vec![(Source::Modrinth, plan(&["vault"])), (Source::Hangar, plan(&["papi"]))],
            not_found: vec!["Nope".into()],
        };
        let c = DepConfirm::for_missing(missing, "Paper 1.21.4".into());
        assert!(c.needs_confirmation());
        assert_eq!(c.dependency_titles(), ["VAULT", "PAPI"], "no target: everything is a dependency");
        assert_eq!(c.summary().id, "local-deps-summary-missing");
        assert_eq!(c.warnings(), vec![DepWarning::NotFound("Nope".into())]);
        assert_eq!(c.versions().len(), 2);
    }

    #[test]
    fn toast_messages() {
        let m = installed_message(Some("Shop"), &["Shop".into(), "Vault".into(), "PAPI".into()]);
        assert_eq!(m.id, "local-deps-toast-installed");
        let m = installed_message(None, &["Vault".into()]);
        assert_eq!(m.id, "local-deps-toast-missing");
        let mock = mock_confirm(Some("EconomyShopGUI"), "Paper 1.21.4");
        assert_eq!(mock.dependency_titles(), ["Vault", "PlaceholderAPI"]);
        assert_eq!(mock.optional().len(), 2);
        assert_eq!(mock.warnings().len(), 3);
        assert!(mock_confirm(None, "").root.is_none());
    }
}
