//! "Update modpack" dialog (instance page Update button, instance menu "Modpack versions…"):
//! installed → chosen version (update, downgrade or switch), changelog, a dry-run summary of the
//! changes, the conflict policy for files the user changed and a backup option. Applying runs
//! [`crate::services::pack_apply::run`] as a job holding the instance lock.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use hermes_core::jobs::JobKind;
use hermes_core::{Locale, Message};
use hermes_instance::modpack::{ConflictPolicy, PackChannel};
use hermes_platforms::{Platform, ProjectVersion, ReleaseChannel};

use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::pack_apply::{self, Analysis, Clients, UpdateRequest};
use crate::services::pack_updates::{self, selectable_versions, version_label};
use crate::services::{AppModels, JobCtx, JobRequest, Services, ToastKind};
use crate::theme::colors;
use crate::ui::kit::{Tone, banner, checkbox, dropdown_menu, dropdown_trigger, format_bytes, modal, pill, radio_card};
use crate::ui::widgets::{ButtonKind, button, icon, icon_button, spinner};

const WIDTH: f32 = 660.;

/// Loading state of a dialog section.
#[derive(Clone)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(Message),
}

pub struct DialogState {
    pub instance_id: String,
    pub name: String,
    pub dir: Option<PathBuf>,
    pub platform: Option<Platform>,
    pub project: Option<String>,
    pub current_id: Option<String>,
    pub current_label: Option<String>,
    pub channel: PackChannel,
    pub versions: Load<Vec<ProjectVersion>>,
    pub selected: Option<String>,
    pub picker_open: bool,
    /// Changelog of the selected version (`None` inside = it has none).
    pub changelog: Load<Option<String>>,
    pub analysis: Load<Analysis>,
    pub policy: ConflictPolicy,
    pub backup: bool,
    tasks: Vec<Task<()>>,
}

/// What a frame renders (copied out of the entity so the render can use `cx` mutably).
struct View {
    instance_id: String,
    name: String,
    current_id: Option<String>,
    current_label: Option<String>,
    channel: PackChannel,
    versions: Load<Vec<ProjectVersion>>,
    selected: Option<String>,
    picker_open: bool,
    changelog: Load<Option<String>>,
    analysis: Load<Analysis>,
    policy: ConflictPolicy,
    backup: bool,
}

#[derive(Default)]
pub struct PackUpdateDialog {
    pub state: Option<DialogState>,
}

fn entity(app: &mut HermesApp, cx: &mut Context<HermesApp>) -> Entity<PackUpdateDialog> {
    app.screen::<PackUpdateDialog>(cx, |cx| cx.new(|_| PackUpdateDialog::default()))
}

/// Opens the dialog for an instance (Update button, instance menu).
pub fn open(app: &mut HermesApp, instance_id: &str, cx: &mut Context<HermesApp>) {
    let Some(inst) = AppModels::get(cx).instances.read(cx).get(instance_id).cloned() else { return };
    let mock = Services::get(cx).mock;
    let known = pack_updates::update_for(instance_id, cx);
    let source = inst.config.as_ref().and_then(|c| c.source.clone());
    let pack = inst.dir.as_ref().and_then(|d| pack_updates::pack_ref(instance_id, d, source.as_ref()));
    let state = DialogState {
        instance_id: inst.id.clone(),
        name: inst.name.clone(),
        dir: inst.dir.clone(),
        platform: pack.as_ref().map(|p| p.platform).or(mock.then_some(Platform::CurseForge)),
        project: pack.as_ref().map(|p| p.project.clone()),
        current_id: pack.as_ref().and_then(|p| p.version.clone()).or(mock.then(|| "6400001".to_owned())),
        current_label: pack
            .as_ref()
            .and_then(|p| p.version_name.clone())
            .or_else(|| known.as_ref().and_then(|k| k.current.clone())),
        channel: pack.as_ref().map(|p| p.channel).unwrap_or_default(),
        versions: Load::Loading,
        selected: known.map(|k| k.latest.id),
        picker_open: false,
        changelog: Load::Loading,
        analysis: Load::Loading,
        policy: ConflictPolicy::KeepMine,
        backup: true,
        tasks: Vec::new(),
    };
    let e = entity(app, cx);
    e.update(cx, |d, _| d.state = Some(state));
    load_versions(&e, cx);
}

fn close(app: &mut HermesApp, cx: &mut Context<HermesApp>) {
    if let Some(e) = app.screen_existing::<PackUpdateDialog>(cx) {
        e.update(cx, |d, cx| {
            d.state = None;
            cx.notify();
        });
    }
}

fn load_versions(e: &Entity<PackUpdateDialog>, cx: &mut App) {
    if Services::get(cx).mock {
        let versions = crate::mock::pack_versions();
        e.update(cx, |d, cx| {
            if let Some(s) = &mut d.state {
                if s.current_label.is_none() {
                    s.current_label = Some("2.13".into());
                }
                s.versions = Load::Ready(versions);
                s.selected.get_or_insert_with(|| "6400002".into());
            }
            cx.notify();
        });
        select(e, None, cx);
        return;
    }
    let Some((platform, project)) = e.read(cx).state.as_ref().and_then(|s| Some((s.platform?, s.project.clone()?)))
    else {
        e.update(cx, |d, cx| {
            if let Some(s) = &mut d.state {
                s.versions = Load::Failed(Message::new("pack-update-unknown-source"));
            }
            cx.notify();
        });
        return;
    };
    let cached = pack_updates::model(cx).and_then(|m| m.read(cx).cache.lock().ok()?.get(platform, &project));
    if let Some(v) = cached {
        set_versions(e, (*v).clone(), cx);
        return;
    }
    let clients = Clients::new(Services::get(cx).http.clone());
    let task = crate::rt::spawn(cx, async move { clients.versions(platform, &project).await });
    let e2 = e.clone();
    let t = cx.spawn(async move |cx| {
        let r = task.await;
        cx.update(|cx| match r {
            Ok(Ok(v)) => set_versions(&e2, v, cx),
            Ok(Err(err)) => e2.update(cx, |d, cx| {
                if let Some(s) = &mut d.state {
                    s.versions = Load::Failed(err.to_user_error().message);
                }
                cx.notify();
            }),
            Err(_) => {}
        });
    });
    e.update(cx, |d, _| {
        if let Some(s) = &mut d.state {
            s.tasks.push(t);
        }
    });
}

fn set_versions(e: &Entity<PackUpdateDialog>, versions: Vec<ProjectVersion>, cx: &mut App) {
    e.update(cx, |d, cx| {
        if let Some(s) = &mut d.state {
            if s.current_label.is_none() {
                s.current_label =
                    s.current_id.as_deref().and_then(|id| versions.iter().find(|v| v.id == id)).map(version_label);
            }
            if s.selected.is_none() {
                s.selected = pack_updates::pick_update(&versions, s.current_id.as_deref(), s.channel)
                    .or_else(|| versions.iter().find(|v| pack_updates::channel_allows(s.channel, v.channel)))
                    .map(|v| v.id.clone());
            }
            s.versions = Load::Ready(versions);
        }
        cx.notify();
    });
    select(e, None, cx);
}

/// Selects a version (or re-runs the selected one) and loads its changelog and dry run.
fn select(e: &Entity<PackUpdateDialog>, id: Option<String>, cx: &mut App) {
    let mock = Services::get(cx).mock;
    let snapshot = e.update(cx, |d, cx| {
        let s = d.state.as_mut()?;
        if let Some(id) = id {
            s.selected = Some(id);
        }
        s.picker_open = false;
        s.tasks.clear();
        let Load::Ready(versions) = &s.versions else { return None };
        let v = versions.iter().find(|v| Some(&v.id) == s.selected.as_ref())?.clone();
        cx.notify();
        if Some(&v.id) == s.current_id.as_ref() {
            s.changelog = Load::Ready(v.changelog.clone());
            s.analysis = Load::Ready(Analysis::default());
            return None;
        }
        s.changelog = Load::Loading;
        s.analysis = Load::Loading;
        Some((v, s.instance_id.clone(), s.dir.clone(), s.policy))
    });
    let Some((version, instance_id, dir, policy)) = snapshot else { return };
    if mock {
        e.update(cx, |d, cx| {
            if let Some(s) = &mut d.state {
                s.changelog = Load::Ready(version.changelog.as_deref().map(pack_updates::plain_changelog));
                s.analysis = Load::Ready(crate::mock::pack_analysis());
            }
            cx.notify();
        });
        return;
    }
    let Some(dir) = dir else { return };
    let services = Services::get(cx);
    let clients = Clients::new(services.http.clone());
    let req = UpdateRequest {
        instance_id,
        instance_dir: dir,
        target: version.clone(),
        policy,
        backup: false,
        dirs: services.dirs.clone(),
        http: services.http.clone(),
        global: cx.global::<crate::settings::AppSettings>().config.clone(),
        parallel: cx.global::<crate::settings::AppSettings>().config.downloads.max_parallel,
    };
    let v2 = version.clone();
    let changelog = crate::rt::spawn(cx, async move { clients.changelog(&v2).await });
    let analysis = crate::rt::spawn(cx, pack_apply::analyze(req, JobCtx::detached()));
    let (e1, e2) = (e.clone(), e.clone());
    let selected = version.id.clone();
    let selected2 = version.id.clone();
    let t1 = cx.spawn(async move |cx| {
        let c = changelog.await.ok().flatten();
        cx.update(|cx| {
            e1.update(cx, |d, cx| {
                if let Some(s) = d.state.as_mut().filter(|s| s.selected.as_deref() == Some(&selected)) {
                    s.changelog = Load::Ready(c);
                    cx.notify();
                }
            })
        });
    });
    let t2 = cx.spawn(async move |cx| {
        let r = analysis.await;
        cx.update(|cx| {
            e2.update(cx, |d, cx| {
                if let Some(s) = d.state.as_mut().filter(|s| s.selected.as_deref() == Some(&selected2)) {
                    s.analysis = match r {
                        Ok(Ok(a)) => Load::Ready(a),
                        Ok(Err(err)) => Load::Failed(err.message),
                        Err(_) => Load::Failed(Message::new("error-internal")),
                    };
                    cx.notify();
                }
            })
        });
    });
    e.update(cx, |d, _| {
        if let Some(s) = &mut d.state {
            s.tasks.push(t1);
            s.tasks.push(t2);
        }
    });
}

/// Saves the channel preference in `pack.json` and checks the instance again.
fn set_channel(e: &Entity<PackUpdateDialog>, channel: PackChannel, cx: &mut App) {
    let snapshot = e.update(cx, |d, cx| {
        let s = d.state.as_mut()?;
        s.channel = channel;
        cx.notify();
        Some((s.instance_id.clone(), s.dir.clone()))
    });
    let Some((id, Some(dir))) = snapshot else { return };
    let source = AppModels::get(cx).instances.read(cx).get(&id).and_then(|i| i.config.as_ref()?.source.clone());
    let save = crate::rt::spawn_blocking(cx, move || {
        let mut state = pack_apply::load_state(&dir, source.as_ref())?;
        state.channel = channel;
        state.save(&dir).ok()
    });
    cx.spawn(async move |cx| {
        let _ = save.await;
        cx.update(|cx| {
            if let Some(m) = pack_updates::model(cx) {
                m.update(cx, |u, cx| u.check(Some(&id), cx));
            }
        });
    })
    .detach();
}

/// Submits the update job and closes the dialog.
fn apply(app: &mut HermesApp, cx: &mut Context<HermesApp>) {
    let Some(e) = app.screen_existing::<PackUpdateDialog>(cx) else { return };
    let Some((req, name)) = e.read(cx).state.as_ref().and_then(|s| {
        let Load::Ready(versions) = &s.versions else { return None };
        let target = versions.iter().find(|v| Some(&v.id) == s.selected.as_ref())?.clone();
        let services = Services::get(cx);
        let settings = cx.global::<crate::settings::AppSettings>();
        Some((
            UpdateRequest {
                instance_id: s.instance_id.clone(),
                instance_dir: s.dir.clone().unwrap_or_default(),
                target,
                policy: s.policy,
                backup: s.backup,
                dirs: services.dirs.clone(),
                http: services.http.clone(),
                global: settings.config.clone(),
                parallel: settings.config.downloads.max_parallel,
            },
            s.name.clone(),
        ))
    }) else {
        return;
    };
    close(app, cx);
    let id = req.instance_id.clone();
    let title = pack_apply::job_title(&name, &version_label(&req.target));
    if Services::get(cx).mock {
        AppModels::get(cx).toasts.update(cx, |t, cx| {
            t.push(ToastKind::Info, Message::new("pack-update-mock-applied"), None, cx);
        });
        return;
    }
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::UpdateContent, title).instance(id.clone()),
            move |ctx| pack_apply::run(req.clone(), ctx),
            move |outcome: pack_apply::Outcome, cx| {
                if let Some(m) = pack_updates::model(cx) {
                    m.update(cx, |u, cx| u.clear(&id, cx));
                }
                let models = AppModels::get(cx);
                models.instances.update(cx, |l, cx| l.refresh(cx));
                let msg = if outcome.missing > 0 {
                    Message::new("pack-update-done-missing")
                        .arg("version", outcome.version.clone())
                        .arg("count", outcome.missing as i64)
                } else {
                    Message::new("pack-update-done").arg("version", outcome.version.clone())
                };
                models.toasts.update(cx, |t, cx| {
                    t.push(ToastKind::Success, msg, None, cx);
                });
            },
            cx,
        );
    });
}

/// Short numeric date of an RFC 3339 timestamp, per locale (`12/5/2026`, `05/12/2026`).
pub fn short_date(rfc3339: &str, locale: Locale) -> String {
    let Some(d) = rfc3339.get(..10) else { return String::new() };
    let mut p = d.split('-');
    let (Some(y), Some(m), Some(day)) = (p.next(), p.next(), p.next()) else { return d.to_owned() };
    let (m, day): (u32, u32) = (m.parse().unwrap_or(0), day.parse().unwrap_or(0));
    match locale {
        Locale::EnUs => format!("{m}/{day}/{y}"),
        Locale::PtBr => format!("{day:02}/{m:02}/{y}"),
    }
}

fn channel_id(c: ReleaseChannel) -> &'static str {
    match c {
        ReleaseChannel::Release => "pack-update-channel-release",
        ReleaseChannel::Beta => "pack-update-channel-beta",
        ReleaseChannel::Alpha => "pack-update-channel-alpha",
    }
}

/// Dev/screenshot helper (mock mode): `HERMES_START_PACK_UPDATE=<instance id>` opens the dialog once.
static STARTUP_OPENED: AtomicBool = AtomicBool::new(false);

/// The dialog, when open (rendered by the shell above the page).
pub fn render_dialog(app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> Option<AnyElement> {
    if Services::get(cx).mock
        && let Ok(id) = std::env::var("HERMES_START_PACK_UPDATE")
        && !STARTUP_OPENED.swap(true, Ordering::Relaxed)
        && AppModels::get(cx).instances.read(cx).loaded
    {
        open(app, &id, cx);
    }
    let e = app.screen_existing::<PackUpdateDialog>(cx)?;
    let c = colors(cx);
    let locale = cx.global::<I18n>().locale();
    let models = AppModels::get(cx);
    let body = {
        let s = {
            let st = e.read(cx).state.as_ref()?;
            View {
                instance_id: st.instance_id.clone(),
                name: st.name.clone(),
                current_id: st.current_id.clone(),
                current_label: st.current_label.clone(),
                channel: st.channel,
                versions: st.versions.clone(),
                selected: st.selected.clone(),
                picker_open: st.picker_open,
                changelog: st.changelog.clone(),
                analysis: st.analysis.clone(),
                policy: st.policy,
                backup: st.backup,
            }
        };
        let running = models.sessions.read(cx).is_running(&s.instance_id);
        let busy = models.jobs.read(cx).is_locked(&s.instance_id);
        let versions: Vec<ProjectVersion> = match &s.versions {
            Load::Ready(v) => selectable_versions(v, s.current_id.as_deref(), s.channel).into_iter().cloned().collect(),
            _ => Vec::new(),
        };
        let selected = versions.iter().find(|v| Some(&v.id) == s.selected.as_ref()).cloned();
        let is_current = selected.as_ref().is_some_and(|v| Some(&v.id) == s.current_id.as_ref());
        let current_pos = versions.iter().position(|v| Some(&v.id) == s.current_id.as_ref());
        let selected_pos = versions.iter().position(|v| Some(&v.id) == s.selected.as_ref());
        let downgrade = matches!((current_pos, selected_pos), (Some(c), Some(s)) if s > c);
        let current_label: SharedString =
            s.current_label.clone().map(SharedString::from).unwrap_or_else(|| t(cx, "pack-update-unknown-version"));

        // Header.
        let header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(24.))
            .pt(px(20.))
            .pb(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(36.))
                    .rounded(px(10.))
                    .bg(c.accent_soft)
                    .child(icon(IconName::CircleArrowUp, 18., c.accent)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "pack-update-title")))
                    .child(div().text_size(px(12.)).text_color(c.muted).truncate().child(s.name.clone())),
            )
            .child(
                icon_button("pack-update-close", IconName::X, 30., false, cx)
                    .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
            );

        // Installed → target.
        let e_pick = e.clone();
        let picker_label: SharedString = match (&s.versions, &selected) {
            (Load::Loading, _) => t(cx, "pack-update-loading-versions"),
            (Load::Failed(m), _) => cx.global::<I18n>().message(m).into(),
            (Load::Ready(_), Some(v)) => version_label(v).into(),
            (Load::Ready(_), None) => t(cx, "pack-update-pick-version"),
        };
        let picker = div()
            .relative()
            .flex_1()
            .child(dropdown_trigger("pack-update-version", Some(IconName::Package), picker_label, s.picker_open, cx, {
                let e = e_pick.clone();
                move |_, _, cx| {
                    e.update(cx, |d, cx| {
                        if let Some(s) = &mut d.state {
                            s.picker_open = !s.picker_open;
                        }
                        cx.notify();
                    })
                }
            }))
            .when(s.picker_open && !versions.is_empty(), |d| {
                let items: Vec<(SharedString, bool)> = versions
                    .iter()
                    .map(|v| {
                        let mut label = format!(
                            "{} · {} · {}",
                            version_label(v),
                            t(cx, channel_id(v.channel)),
                            short_date(&v.date, locale)
                        );
                        if Some(&v.id) == s.current_id.as_ref() {
                            label.push_str(&format!(" · {}", t(cx, "pack-update-installed-tag")));
                        }
                        (label.into(), Some(&v.id) == s.selected.as_ref())
                    })
                    .collect();
                let ids: Vec<String> = versions.iter().map(|v| v.id.clone()).collect();
                let e = e_pick.clone();
                d.child(dropdown_menu("pack-update-versions", items, cx, move |_, i, _, cx| {
                    if let Some(id) = ids.get(i) {
                        select(&e, Some(id.clone()), cx);
                    }
                }))
            });
        let versions_row = div()
            .flex()
            .flex_none()
            .items_end()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .w(px(180.))
                    .child(crate::ui::kit::field_label(t(cx, "pack-update-installed"), &c))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(36.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .bg(c.surface2)
                            .border_1()
                            .border_color(c.border)
                            .child(icon(IconName::Package, 15., c.muted))
                            .child(div().truncate().child(current_label)),
                    ),
            )
            .child(div().h(px(36.)).flex().items_center().child(icon(IconName::ArrowRight, 16., c.muted)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(px(6.))
                    .child(crate::ui::kit::field_label(t(cx, "pack-update-target"), &c))
                    .child(picker),
            );
        let e_ch = e.clone();
        let include_pre = s.channel != PackChannel::Release;
        let channel_row = checkbox(
            "pack-update-prereleases",
            t(cx, "pack-update-include-prereleases"),
            include_pre,
            None,
            cx,
            move |_, on, _, cx| {
                set_channel(&e_ch, if on { PackChannel::Alpha } else { PackChannel::Release }, cx);
            },
        );

        // Changelog.
        let changelog: AnyElement = match &s.changelog {
            Load::Loading => loading_line(t(cx, "pack-update-loading-changelog"), cx),
            Load::Ready(Some(text)) => div()
                .id("pack-update-changelog")
                .flex_none()
                .max_h(px(130.))
                .overflow_y_scroll()
                .p(px(12.))
                .rounded(px(8.))
                .bg(c.bg)
                .border_1()
                .border_color(c.border)
                .text_size(px(12.))
                .text_color(c.muted)
                .children(text.lines().map(|l| div().min_h(px(16.)).child(SharedString::from(l.to_owned()))))
                .into_any_element(),
            Load::Ready(None) | Load::Failed(_) => div()
                .text_size(px(12.))
                .text_color(c.subtle)
                .child(t(cx, "pack-update-no-changelog"))
                .into_any_element(),
        };

        // Summary of changes.
        let summary: AnyElement = match (&s.analysis, is_current) {
            (_, true) => div().text_color(c.muted).child(t(cx, "pack-update-same-version")).into_any_element(),
            (Load::Loading, _) => loading_line(t(cx, "pack-update-analyzing"), cx),
            (Load::Failed(m), _) => {
                banner(Tone::Danger, cx.global::<I18n>().message(m).into(), None, &c).into_any_element()
            }
            (Load::Ready(a), _) => summary_view(a, cx),
        };
        let conflicts = matches!(&s.analysis, Load::Ready(a) if !a.summary.conflicts.is_empty());
        let e_pol = e.clone();
        let e_pol2 = e.clone();
        let policy_row = div()
            .flex()
            .flex_none()
            .gap(px(10.))
            .child(radio_card(
                "pack-update-keep",
                Some(IconName::UserCheck),
                t(cx, "pack-update-keep-mine"),
                t(cx, "pack-update-keep-mine-desc"),
                s.policy == ConflictPolicy::KeepMine,
                78.,
                cx,
                move |_, _, cx| set_policy(&e_pol, ConflictPolicy::KeepMine, cx),
            ))
            .child(radio_card(
                "pack-update-use-pack",
                Some(IconName::Package),
                t(cx, "pack-update-use-pack"),
                t(cx, "pack-update-use-pack-desc"),
                s.policy == ConflictPolicy::UsePack,
                78.,
                cx,
                move |_, _, cx| set_policy(&e_pol2, ConflictPolicy::UsePack, cx),
            ));
        let e_bk = e.clone();
        let backup_row = checkbox(
            "pack-update-backup",
            t(cx, "pack-update-backup"),
            s.backup,
            Some(t(cx, "pack-update-backup-hint")),
            cx,
            move |_, on, _, cx| {
                e_bk.update(cx, |d, cx| {
                    if let Some(s) = &mut d.state {
                        s.backup = on;
                    }
                    cx.notify();
                })
            },
        );

        let ready = matches!(s.analysis, Load::Ready(_)) && selected.is_some() && !is_current;
        let blocked = running || busy;
        let action_label = match &selected {
            Some(v) if downgrade => ta(cx, "pack-update-action-switch", crate::args![("version", version_label(v))]),
            Some(v) => ta(cx, "pack-update-action-update", crate::args![("version", version_label(v))]),
            None => t(cx, "pack-update-action-update-plain"),
        };
        let update_btn =
            button("pack-update-apply", ButtonKind::Primary, Some(IconName::CircleArrowUp), action_label, false, cx)
                .when(!ready || blocked, |b| b.opacity(0.5).cursor_default())
                .when(ready && !blocked, |b| b.on_click(cx.listener(|this, _, _, cx| apply(this, cx))));
        let cancel_btn = button("pack-update-cancel", ButtonKind::Secondary, None, t(cx, "action-cancel"), false, cx)
            .on_click(cx.listener(|this, _, _, cx| close(this, cx)));

        div()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("pack-update-body")
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .px(px(24.))
                    .pb(px(16.))
                    .max_h(px(560.))
                    .overflow_y_scroll()
                    .child(versions_row)
                    .child(channel_row)
                    .when(downgrade, |d| {
                        d.child(banner(Tone::Warning, t(cx, "pack-update-downgrade-warning"), None, &c))
                    })
                    .when(running, |d| d.child(banner(Tone::Warning, t(cx, "pack-update-running"), None, &c)))
                    .child(section_title(t(cx, "pack-update-changelog"), cx))
                    .child(changelog)
                    .child(section_title(t(cx, "pack-update-changes"), cx))
                    .child(summary)
                    .when(!is_current, |d| {
                        d.child(section_title(
                            if conflicts {
                                t(cx, "pack-update-conflicts-title")
                            } else {
                                t(cx, "pack-update-policy-title")
                            },
                            cx,
                        ))
                        .child(policy_row)
                        .child(backup_row)
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(24.))
                    .py(px(14.))
                    .border_t_1()
                    .border_color(c.border)
                    .child(icon(IconName::ShieldCheck, 14., c.subtle))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(c.subtle)
                            .child(t(cx, "pack-update-user-files-kept")),
                    )
                    .child(cancel_btn)
                    .child(update_btn),
            )
    };
    Some(modal("pack-update-modal", WIDTH, body, cx, |this, _, cx| close(this, cx)))
}

fn set_policy(e: &Entity<PackUpdateDialog>, policy: ConflictPolicy, cx: &mut App) {
    e.update(cx, |d, cx| {
        if let Some(s) = &mut d.state {
            s.policy = policy;
        }
        cx.notify();
    });
}

fn section_title(text: SharedString, cx: &App) -> gpui_kit::Div {
    let c = colors(cx);
    div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text).child(text)
}

fn loading_line(text: SharedString, cx: &App) -> AnyElement {
    let c = colors(cx);
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(12.))
        .text_color(c.muted)
        .child(spinner(14., c.muted))
        .child(text)
        .into_any_element()
}

fn summary_view(a: &Analysis, cx: &App) -> AnyElement {
    let c = colors(cx);
    let s = &a.summary;
    let n = |v: usize| v as i64;
    let row = |glyph: IconName, color: gpui_kit::Hsla, text: SharedString, detail: Option<String>| {
        div().flex().items_start().gap(px(10.)).py(px(5.)).child(div().pt(px(1.)).child(icon(glyph, 14., color))).child(
            div().flex().flex_col().flex_1().min_w_0().child(div().child(text)).when_some(detail, |d, t| {
                d.child(div().text_size(px(11.)).text_color(c.subtle).line_clamp(2).child(SharedString::from(t)))
            }),
        )
    };
    let names = |v: &[String]| {
        let shown: Vec<&str> = v.iter().take(4).map(String::as_str).collect();
        let mut s = shown.join(", ");
        if v.len() > 4 {
            s.push_str(", …");
        }
        (!v.is_empty()).then_some(s)
    };
    let mut rows: Vec<AnyElement> = Vec::new();
    if let Some(ch) = &a.loader_change {
        let target = match (&ch.loader, &ch.loader_version) {
            (hermes_core::LoaderKind::Vanilla, _) | (_, None) => format!("Minecraft {}", ch.game_version),
            (l, Some(v)) => format!("Minecraft {} · {} {v}", ch.game_version, l.display_name()),
        };
        rows.push(
            row(
                IconName::Layers,
                c.accent,
                ta(cx, "pack-update-loader-change", crate::args![("target", target)]),
                None,
            )
            .into_any_element(),
        );
    }
    if !s.mods_updated.is_empty() {
        rows.push(
            row(
                IconName::RefreshCw,
                c.accent,
                ta(cx, "pack-update-mods-updated", crate::args![("count", n(s.mods_updated.len()))]),
                names(&s.mods_updated),
            )
            .into_any_element(),
        );
    }
    if !s.mods_added.is_empty() {
        rows.push(
            row(
                IconName::Plus,
                c.success,
                ta(cx, "pack-update-mods-added", crate::args![("count", n(s.mods_added.len()))]),
                names(&s.mods_added),
            )
            .into_any_element(),
        );
    }
    if !s.mods_removed.is_empty() {
        rows.push(
            row(
                IconName::Minus,
                c.danger,
                ta(cx, "pack-update-mods-removed", crate::args![("count", n(s.mods_removed.len()))]),
                names(&s.mods_removed),
            )
            .into_any_element(),
        );
    }
    let other = s.files_added + s.files_changed + s.files_removed;
    if other > 0 {
        rows.push(
            row(
                IconName::FileCog,
                c.muted,
                ta(
                    cx,
                    "pack-update-files-changed",
                    crate::args![
                        ("added", n(s.files_added)),
                        ("changed", n(s.files_changed)),
                        ("removed", n(s.files_removed))
                    ],
                ),
                None,
            )
            .into_any_element(),
        );
    }
    if !s.conflicts.is_empty() {
        rows.push(
            row(
                IconName::TriangleAlert,
                c.warning,
                ta(cx, "pack-update-conflicts", crate::args![("count", n(s.conflicts.len()))]),
                names(&s.conflicts),
            )
            .into_any_element(),
        );
    }
    if !s.kept_modified.is_empty() {
        rows.push(
            row(
                IconName::UserCheck,
                c.muted,
                ta(cx, "pack-update-kept-modified", crate::args![("count", n(s.kept_modified.len()))]),
                names(&s.kept_modified),
            )
            .into_any_element(),
        );
    }
    if a.manual > 0 {
        rows.push(
            row(
                IconName::Download,
                c.warning,
                ta(cx, "pack-update-manual", crate::args![("count", n(a.manual))]),
                None,
            )
            .into_any_element(),
        );
    }
    if rows.is_empty() {
        rows.push(div().text_color(c.muted).child(t(cx, "pack-update-no-changes")).into_any_element());
    }
    let footer = a.download_bytes > 0;
    div()
        .flex()
        .flex_col()
        .flex_none()
        .px(px(12.))
        .py(px(6.))
        .rounded(px(8.))
        .bg(c.surface2)
        .border_1()
        .border_color(c.border)
        .children(rows)
        .when(footer, |d| {
            d.child(
                div()
                    .pt(px(6.))
                    .mt(px(2.))
                    .border_t_1()
                    .border_color(c.border)
                    .text_size(px(12.))
                    .text_color(c.subtle)
                    .child(ta(
                        cx,
                        "pack-update-download-size",
                        crate::args![("size", format_bytes(a.download_bytes, cx))],
                    )),
            )
        })
        .when(a.reconstructed, |d| {
            d.child(div().pt(px(6.)).text_size(px(12.)).text_color(c.subtle).child(t(cx, "pack-update-reconstructed")))
        })
        .into_any_element()
}

/// "Update" button of the instance header (only when an update is known).
pub fn header_button(app_id: &str, cx: &mut Context<HermesApp>) -> Option<AnyElement> {
    let info = pack_updates::update_for(app_id, cx)?;
    let c = colors(cx);
    let id = app_id.to_owned();
    let tip = ta(cx, "pack-update-button-tip", crate::args![("version", info.label())]);
    Some(
        div()
            .id("instance-pack-update")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(38.))
            .px(px(14.))
            .rounded(px(8.))
            .bg(c.warning_soft)
            .border_1()
            .border_color(c.warning.opacity(0.45))
            .text_color(c.text)
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(move |s| s.bg(c.warning.opacity(0.25)))
            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
            .child(icon(IconName::CircleArrowUp, 15., c.warning))
            .child(t(cx, "pack-update-button"))
            .child(pill(info.label(), c.warning, c.surface2))
            .on_click(cx.listener(move |this, _, _, cx| open(this, &id, cx)))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_follow_the_locale() {
        assert_eq!(short_date("2026-12-05T18:20:00Z", Locale::EnUs), "12/5/2026");
        assert_eq!(short_date("2026-12-05T18:20:00Z", Locale::PtBr), "05/12/2026");
        assert_eq!(short_date("bad", Locale::EnUs), "");
    }
}
