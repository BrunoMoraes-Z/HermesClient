//! Backups, Databases, Schedules, Network, Startup and Settings tabs of a panel server
//! (frames 25–30).

use std::collections::{BTreeSet, HashMap};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use hermes_core::Message;
use hermes_core::jobs::JobKind;
use hermes_servers::ConnectionTarget;
use hermes_servers::panel::{
    Allocation, Backup, BackupRequest, Database, PowerSignal, Schedule, ScheduleCron, Startup,
};

use super::panel::{Load, PanelPage};
use super::{Dialog, PanelTab, PromptKind, btn, col_head, section_head, tile};
use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::server_hub::{self as hub, HubError, HubModel};
use crate::services::{AppModels, JobRequest};
use crate::theme::{Palette, colors};
use crate::ui::kit::{activatable, card, format_bytes, mono};
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, icon};

#[derive(Debug, Clone, PartialEq)]
pub enum VarState {
    Saving,
    Saved,
    Failed(HubError),
}

pub struct TabsData {
    pub backups: Load<Vec<Backup>>,
    pub databases: Load<Vec<Database>>,
    pub schedules: Load<Vec<Schedule>>,
    pub allocations: Load<Vec<Allocation>>,
    pub startup: Load<Startup>,
    pub selected_schedule: usize,
    pub var_inputs: HashMap<String, Entity<InputState>>,
    pub var_state: HashMap<String, VarState>,
    /// Variables changed in this session (the "restart to apply" banner).
    pub changed_vars: BTreeSet<String>,
    pub alias: Entity<InputState>,
    alias_loaded: bool,
}

impl TabsData {
    pub fn new(window: &mut Window, cx: &mut Context<PanelPage>) -> Self {
        let alias = cx.new(|cx| InputState::new(window, cx));
        Self {
            backups: Load::Idle,
            databases: Load::Idle,
            schedules: Load::Idle,
            allocations: Load::Idle,
            startup: Load::Idle,
            selected_schedule: 0,
            var_inputs: HashMap::new(),
            var_state: HashMap::new(),
            changed_vars: BTreeSet::new(),
            alias,
            alias_loaded: false,
        }
    }
}

impl PanelPage {
    pub fn reload_backups(&mut self, cx: &mut Context<Self>) {
        if Self::mock(cx) {
            if matches!(self.data.backups, Load::Idle) {
                self.data.backups = Load::Ready(hub::mock::backups());
            }
            return;
        }
        if !matches!(self.data.backups, Load::Ready(_)) {
            self.data.backups = Load::Loading;
        }
        self.request(
            cx,
            |c, id| async move { c.list_backups(&id, 1).await.map(|p| p.items) },
            |s, r, _| {
                s.data.backups = match r {
                    Ok(v) => Load::Ready(v),
                    Err(e) => Load::Failed(e),
                };
            },
        );
    }

    pub(super) fn load_tab(&mut self, tab: PanelTab, cx: &mut Context<Self>) {
        let mock = Self::mock(cx);
        match tab {
            PanelTab::Backups if matches!(self.data.backups, Load::Idle) => self.reload_backups(cx),
            PanelTab::Databases if matches!(self.data.databases, Load::Idle) => {
                if mock {
                    self.data.databases = Load::Ready(hub::mock::databases());
                    return;
                }
                self.data.databases = Load::Loading;
                self.request(
                    cx,
                    |c, id| async move { c.list_databases(&id).await },
                    |s, r, _| {
                        s.data.databases = r.map_or_else(Load::Failed, Load::Ready);
                    },
                );
            }
            PanelTab::Schedules if matches!(self.data.schedules, Load::Idle) => {
                if mock {
                    self.data.schedules = Load::Ready(hub::mock::schedules());
                    return;
                }
                self.data.schedules = Load::Loading;
                self.request(
                    cx,
                    |c, id| async move { c.list_schedules(&id).await },
                    |s, r, _| {
                        s.data.schedules = r.map_or_else(Load::Failed, Load::Ready);
                    },
                );
            }
            PanelTab::Network if matches!(self.data.allocations, Load::Idle) => {
                if mock {
                    self.data.allocations = Load::Ready(hub::mock::allocations());
                    return;
                }
                self.data.allocations = Load::Loading;
                self.request(
                    cx,
                    |c, id| async move { c.list_allocations(&id).await },
                    |s, r, _| {
                        s.data.allocations = r.map_or_else(Load::Failed, Load::Ready);
                    },
                );
            }
            PanelTab::Startup if matches!(self.data.startup, Load::Idle) => {
                if mock {
                    self.data.startup = Load::Ready(hub::mock::startup());
                    if std::env::var("HERMES_MOCK_HUB").is_ok_and(|v| v == "startup-changed") {
                        self.data.changed_vars.insert("MINECRAFT_VERSION".into());
                        self.data.var_state.insert("MINECRAFT_VERSION".into(), VarState::Saved);
                    }
                    return;
                }
                self.data.startup = Load::Loading;
                self.request(
                    cx,
                    |c, id| async move { c.startup(&id).await },
                    |s, r, _| {
                        s.data.startup = r.map_or_else(Load::Failed, Load::Ready);
                    },
                );
            }
            _ => {}
        }
    }

    fn ensure_var_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(startup) = self.data.startup.ready().cloned() else { return };
        for v in &startup.variables {
            if self.data.var_inputs.contains_key(&v.env_variable) {
                continue;
            }
            let value = v.server_value.clone().unwrap_or_else(|| v.default_value.clone());
            let input = cx.new(|cx| {
                let mut s = InputState::new(window, cx);
                s.set_value(value, window, cx);
                s
            });
            let key = v.env_variable.clone();
            cx.subscribe(&input, move |s: &mut PanelPage, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    s.save_variable(&key, cx);
                }
            })
            .detach();
            self.data.var_inputs.insert(v.env_variable.clone(), input);
        }
    }

    /// Saves an edited startup variable (on blur / Enter) when its value changed.
    fn save_variable(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(input) = self.data.var_inputs.get(key) else { return };
        let value = input.read(cx).value().to_string();
        let Some(Load::Ready(startup)) = Some(&self.data.startup) else { return };
        let Some(var) = startup.variables.iter().find(|v| v.env_variable == key) else { return };
        let current = var.server_value.clone().unwrap_or_else(|| var.default_value.clone());
        if !var.is_editable || current == value {
            return;
        }
        let key = key.to_owned();
        self.data.var_state.insert(key.clone(), VarState::Saving);
        if Self::mock(cx) {
            self.apply_variable(&key, value);
            return;
        }
        let (k, v) = (key.clone(), value.clone());
        self.request(
            cx,
            move |c, id| async move { c.update_startup_variable(&id, &k, &v).await },
            move |s, r, _| match r {
                Ok(updated) => s.apply_variable(&key, updated.server_value.unwrap_or(value)),
                Err(e) => {
                    s.data.var_state.insert(key, VarState::Failed(e));
                }
            },
        );
        cx.notify();
    }

    fn apply_variable(&mut self, key: &str, value: String) {
        if let Load::Ready(startup) = &mut self.data.startup
            && let Some(var) = startup.variables.iter_mut().find(|v| v.env_variable == key)
        {
            var.server_value = Some(value);
        }
        self.data.var_state.insert(key.to_owned(), VarState::Saved);
        self.data.changed_vars.insert(key.to_owned());
    }
}

fn page_wrap(content: impl IntoElement) -> AnyElement {
    div()
        .id("hub-tab-scroll")
        .flex_1()
        .min_h_0()
        .child(div().flex().flex_col().gap(px(14.)).px(px(28.)).py(px(18.)).child(content))
        .overflow_y_scrollbar()
        .into_any_element()
}

fn load_body<T>(load: &Load<T>, cx: &App) -> Option<AnyElement> {
    let c = colors(cx);
    match load {
        Load::Ready(_) => None,
        Load::Failed(e) => Some(
            crate::ui::kit::banner(crate::ui::kit::Tone::Danger, super::error_text(e, cx), None, &c).into_any_element(),
        ),
        _ => Some(
            div()
                .flex()
                .justify_center()
                .p(px(30.))
                .child(crate::ui::widgets::spinner(20., c.muted))
                .into_any_element(),
        ),
    }
}

fn copy_icon(id: impl Into<gpui_kit::ElementId>, text: String, c: &Palette) -> AnyElement {
    let c = *c;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(move |s| s.bg(c.surface3))
        .child(icon(IconName::Copy, 13., c.muted))
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
        .into_any_element()
}

/// Read-only value box with a copy button (databases, SFTP).
fn value_box(id: &str, label: Option<SharedString>, value: String, c: &Palette, cx: &App) -> Div {
    div().flex().flex_col().flex_1().min_w_0().gap(px(6.)).when_some(label, |d, l| d.child(col_head(l, c))).child(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(34.))
            .pl(px(10.))
            .pr(px(5.))
            .rounded(px(8.))
            .bg(c.bg)
            .border_1()
            .border_color(c.border)
            .child(div().flex_1().min_w_0().truncate().child(mono(value.clone(), cx)))
            .child(copy_icon(gpui_kit::ElementId::Name(format!("hub-copy-{id}").into()), value, c)),
    )
}

pub fn render(
    app: &mut HermesApp,
    p: &Entity<PanelPage>,
    tab: PanelTab,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    p.update(cx, |s, cx| s.load_tab(tab, cx));
    match tab {
        PanelTab::Backups => backups(p, cx),
        PanelTab::Databases => databases(p, cx),
        PanelTab::Schedules => schedules(p, cx),
        PanelTab::Network => network(p, cx),
        PanelTab::Startup => {
            p.update(cx, |s, cx| s.ensure_var_inputs(window, cx));
            startup(p, cx)
        }
        PanelTab::Settings => settings(app, p, window, cx),
        PanelTab::Console | PanelTab::Files => div().into_any_element(),
    }
}

// ---------------------------------------------------------------------------
// Backups

fn short_hash(checksum: &str) -> String {
    let h = checksum.split_once(':').map(|(_, h)| h).unwrap_or(checksum);
    if h.len() > 10 { format!("{}…{}", &h[..4], &h[h.len() - 4..]) } else { h.to_owned() }
}

fn backups(p: &Entity<PanelPage>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let load = p.read(cx).data.backups.clone();
    let limit = p.read(cx).server.as_ref().map(|s| s.feature_limits.backups).unwrap_or(0);
    let list = load.ready().cloned().unwrap_or_default();
    let running = list.iter().filter(|b| b.completed_at.is_none()).count();
    let used = list.len() - running;
    let can_create = limit == 0 || (used as u32) < limit;
    let desc = ta(
        cx,
        "hub-backups-desc",
        crate::args![("used", used as i64), ("limit", i64::from(limit)), ("running", running as i64)],
    );
    let head = div()
        .flex()
        .items_center()
        .child(div().flex_1().child(section_head(t(cx, "hub-tab-backups"), Some(desc), &c)))
        .child(if can_create {
            btn(
                "hub-backup-create",
                ButtonKind::Primary,
                Some(IconName::Plus),
                t(cx, "hub-backup-create"),
                cx,
                |this, w, cx| super::dialog::open_prompt(this, PromptKind::CreateBackup, "", w, cx),
            )
            .into_any_element()
        } else {
            super::btn_disabled("hub-backup-create", Some(IconName::Plus), t(cx, "hub-backup-create"), cx)
                .into_any_element()
        });
    let mut content = div().flex().flex_col().gap(px(14.)).child(head);
    if let Some(b) = load_body(&load, cx) {
        return page_wrap(content.child(b));
    }
    let header = div()
        .flex()
        .items_center()
        .h(px(34.))
        .px(px(16.))
        .border_b_1()
        .border_color(c.border)
        .child(div().flex_1().child(col_head(t(cx, "hub-col-name"), &c)))
        .child(div().w(px(96.)).child(col_head(t(cx, "hub-col-size"), &c)))
        .child(div().w(px(156.)).child(col_head(t(cx, "hub-col-created"), &c)))
        .child(div().w(px(150.)).child(col_head(t(cx, "hub-col-status"), &c)))
        .child(div().w(px(250.)));
    let rows: Vec<AnyElement> = list
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let done = b.completed_at.is_some();
            let sub: SharedString = if !done {
                t(cx, "hub-backup-running-note")
            } else if b.is_locked {
                ta(
                    cx,
                    "hub-backup-locked-note",
                    crate::args![("hash", b.checksum.as_deref().map(short_hash).unwrap_or_default())],
                )
            } else {
                b.checksum.as_deref().map(|h| SharedString::from(format!("sha1 {}", short_hash(h)))).unwrap_or_default()
            };
            let status: AnyElement = if !done {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(c.accent)
                    .child(crate::ui::widgets::spinner(14., c.accent))
                    .child(t(cx, "hub-backup-creating"))
                    .into_any_element()
            } else if b.is_successful {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(c.success)
                    .child(icon(IconName::CircleCheck, 14., c.success))
                    .child(t(cx, "hub-backup-done"))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(c.danger)
                    .child(icon(IconName::CircleX, 14., c.danger))
                    .child(t(cx, "hub-backup-failed"))
                    .into_any_element()
            };
            let (uuid, name) = (b.uuid.clone(), b.name.clone());
            let (u1, n1, u2, n2) = (uuid.clone(), name.clone(), uuid.clone(), name.clone());
            let p_dl = p.clone();
            let locked = b.is_locked;
            let actions: AnyElement = if done && b.is_successful {
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .child(btn(
                        ("hub-backup-dl", i),
                        ButtonKind::Ghost,
                        Some(IconName::Download),
                        t(cx, "hub-download"),
                        cx,
                        move |_, _, cx| download_backup(&p_dl, u1.clone(), n1.clone(), cx),
                    ))
                    .child(btn(
                        ("hub-backup-restore", i),
                        ButtonKind::Secondary,
                        Some(IconName::ArchiveRestore),
                        t(cx, "hub-backup-restore"),
                        cx,
                        move |this, w, cx| {
                            super::dialog::ask(
                                this,
                                Dialog::RestoreBackup { uuid: u2.clone(), name: n2.clone(), truncate: false },
                                w,
                                cx,
                            )
                        },
                    ))
                    .child(backup_menu(p, i, uuid, name, locked, cx))
                    .into_any_element()
            } else {
                div().flex().justify_end().child(backup_menu(p, i, uuid, name, locked, cx)).into_any_element()
            };
            div()
                .flex()
                .items_center()
                .h(px(56.))
                .px(px(16.))
                .when(i > 0, |d| d.border_t_1().border_color(c.border))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(12.))
                        .child(icon(
                            if b.is_locked { IconName::Lock } else { IconName::Archive },
                            16.,
                            if b.is_locked { c.warning } else { c.muted },
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::MEDIUM).truncate().child(if b.name.is_empty() {
                                    b.uuid.clone()
                                } else {
                                    b.name.clone()
                                }))
                                .child(div().text_size(px(12.)).text_color(c.muted).truncate().child(sub)),
                        ),
                )
                .child(div().w(px(96.)).text_color(c.muted).child(if done {
                    format_bytes(b.bytes, cx)
                } else {
                    "—".into()
                }))
                .child(div().w(px(156.)).text_color(c.muted).child(super::when(&b.created_at, false, cx)))
                .child(div().w(px(150.)).child(status))
                .child(div().w(px(250.)).child(actions))
                .into_any_element()
        })
        .collect();
    content = content
        .child(
            card(&c)
                .overflow_hidden()
                .child(header)
                .when(rows.is_empty(), |d| {
                    d.child(div().p(px(24.)).text_center().text_color(c.muted).child(t(cx, "hub-backups-empty")))
                })
                .children(rows),
        )
        .child(crate::ui::kit::banner(crate::ui::kit::Tone::Info, t(cx, "hub-backups-restore-note"), None, &c));
    page_wrap(content)
}

fn backup_menu(
    p: &Entity<PanelPage>,
    i: usize,
    uuid: String,
    name: String,
    locked: bool,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let p = p.clone();
    crate::ui::widgets::icon_button(("hub-backup-more", i), IconName::Ellipsis, 30., false, cx)
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let (p1, u1) = (p.clone(), uuid.clone());
                let (u2, n2) = (uuid.clone(), name.clone());
                let entries = vec![
                    MenuEntry::item(
                        if locked { IconName::LockOpen } else { IconName::Lock },
                        t(cx, if locked { "hub-backup-unlock" } else { "hub-backup-lock" }),
                        move |_, _, cx| {
                            let u = u1.clone();
                            p1.update(cx, |s, cx| toggle_lock(s, u, cx))
                        },
                    ),
                    MenuEntry::Separator,
                    MenuEntry::item(IconName::Trash, t(cx, "action-delete"), move |this, w, cx| {
                        super::dialog::ask(this, Dialog::DeleteBackup { uuid: u2.clone(), name: n2.clone() }, w, cx)
                    })
                    .danger()
                    .disabled(locked),
                ];
                this.open_menu(ev.position, entries, cx);
            }),
        )
        .into_any_element()
}

fn toggle_lock(s: &mut PanelPage, uuid: String, cx: &mut Context<PanelPage>) {
    if PanelPage::mock(cx) {
        if let Load::Ready(list) = &mut s.data.backups
            && let Some(b) = list.iter_mut().find(|b| b.uuid == uuid)
        {
            b.is_locked = !b.is_locked;
        }
        cx.notify();
        return;
    }
    s.request(
        cx,
        move |c, id| async move { c.toggle_backup_lock(&id, &uuid).await },
        |s, r, cx| match r {
            Ok(updated) => {
                if let Load::Ready(list) = &mut s.data.backups
                    && let Some(b) = list.iter_mut().find(|b| b.uuid == updated.uuid)
                {
                    *b = updated;
                }
            }
            Err(e) => super::toast_error(&e, cx),
        },
    );
}

fn download_backup(p: &Entity<PanelPage>, uuid: String, name: String, cx: &mut App) {
    if PanelPage::mock(cx) {
        super::toast_info(Message::new("toast-mock-action"), cx);
        return;
    }
    let (Some(client), Some(id)) = (p.read(cx).client.clone(), p.read(cx).id()) else { return };
    let file_name = format!("{}.tar.gz", sanitize(&if name.is_empty() { uuid.clone() } else { name.clone() }));
    cx.spawn(async move |cx| {
        let Some(f) = rfd::AsyncFileDialog::new().set_file_name(file_name).save_file().await else { return };
        let dest = f.path().to_path_buf();
        cx.update(|cx| {
            let title = Message::new("hub-job-backup-download").arg("name", name.clone());
            AppModels::get(cx).jobs.update(cx, |jobs, cx| {
                jobs.submit(
                    JobRequest::new(JobKind::UpdateContent, title),
                    move |ctx| {
                        let (client, id, uuid, dest) = (client.clone(), id.clone(), uuid.clone(), dest.clone());
                        async move {
                            let sink = ctx.sink();
                            client
                                .download_backup(&id, &uuid, &dest, move |d, t| sink.bytes(d, t))
                                .await
                                .map(drop)
                                .map_err(|e| hub::job_error(&(&e).into()))
                        }
                    },
                    |(), _| {},
                    cx,
                );
            });
        });
    })
    .detach();
}

fn sanitize(name: &str) -> String {
    name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).take(80).collect()
}

pub fn create_backup(app: &mut HermesApp, name: String, cx: &mut Context<HermesApp>) {
    let Some(p) = super::panel::current(app, cx) else { return };
    p.update(cx, |s, cx| {
        if PanelPage::mock(cx) {
            if let Load::Ready(list) = &mut s.data.backups {
                list.insert(
                    0,
                    Backup {
                        uuid: hermes_servers::ConnectionId::new().to_string(),
                        name,
                        created_at: now_rfc3339(),
                        ..Default::default()
                    },
                );
            }
            cx.notify();
            return;
        }
        let req = BackupRequest { name: Some(name), ignored: None, is_locked: false };
        s.request(
            cx,
            move |c, id| async move { c.create_backup(&id, &req).await },
            |s, r, cx| match r {
                Ok(_) => s.reload_backups(cx),
                Err(e) => super::toast_error(&e, cx),
            },
        );
    });
}

fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).unwrap_or_default()
}

pub fn restore_backup(app: &mut HermesApp, uuid: String, truncate: bool, cx: &mut Context<HermesApp>) {
    let Some(p) = super::panel::current(app, cx) else { return };
    p.update(cx, |s, cx| {
        if PanelPage::mock(cx) {
            super::toast_info(Message::new("toast-mock-action"), cx);
            return;
        }
        s.request(
            cx,
            move |c, id| async move { c.restore_backup(&id, &uuid, truncate).await },
            |_, r, cx| match r {
                Ok(()) => super::toast_info(Message::new("hub-backup-restore-started"), cx),
                Err(e) => super::toast_error(&e, cx),
            },
        );
    });
}

pub fn delete_backup(app: &mut HermesApp, uuid: String, cx: &mut Context<HermesApp>) {
    let Some(p) = super::panel::current(app, cx) else { return };
    p.update(cx, |s, cx| {
        if PanelPage::mock(cx) {
            if let Load::Ready(list) = &mut s.data.backups {
                list.retain(|b| b.uuid != uuid);
            }
            cx.notify();
            return;
        }
        s.request(
            cx,
            move |c, id| async move { c.delete_backup(&id, &uuid).await },
            |s, r, cx| match r {
                Ok(()) => s.reload_backups(cx),
                Err(e) => super::toast_error(&e, cx),
            },
        );
    });
}

// ---------------------------------------------------------------------------
// Databases

fn databases(p: &Entity<PanelPage>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let load = p.read(cx).data.databases.clone();
    let limit = p.read(cx).server.as_ref().map(|s| s.feature_limits.databases).unwrap_or(0);
    let list = load.ready().cloned().unwrap_or_default();
    let desc = ta(cx, "hub-databases-desc", crate::args![("used", list.len() as i64), ("limit", i64::from(limit))]);
    let mut content =
        div().flex().flex_col().gap(px(14.)).child(section_head(t(cx, "hub-tab-databases"), Some(desc), &c));
    if let Some(b) = load_body(&load, cx) {
        return page_wrap(content.child(b));
    }
    if list.is_empty() {
        content =
            content.child(card(&c).p(px(24.)).items_center().text_color(c.muted).child(t(cx, "hub-databases-empty")));
    }
    let panel_url = panel_server_url(p, cx);
    for (i, db) in list.iter().enumerate() {
        let address = format!("{}:{}", db.host.address, db.host.port);
        let jdbc = format!("jdbc:mysql://{address}/{}", db.name);
        let from = if db.connections_from == "%" {
            t(cx, "hub-db-from-any")
        } else {
            ta(cx, "hub-db-from", crate::args![("from", db.connections_from.clone())])
        };
        let url = panel_url.clone();
        content = content.child(
            card(&c)
                .p(px(18.))
                .gap(px(14.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(tile(IconName::Database, 36., c.accent, c.accent_soft))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .child(
                                    div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(db.name.clone()),
                                )
                                .child(div().text_size(px(12.)).text_color(c.muted).child(from)),
                        )
                        .child(btn(
                            ("hub-db-open", i),
                            ButtonKind::Secondary,
                            Some(IconName::ExternalLink),
                            t(cx, "hub-db-manage"),
                            cx,
                            move |_, _, cx| cx.open_url(&url),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(value_box(&format!("db-addr-{i}"), Some(t(cx, "hub-db-address")), address, &c, cx))
                        .child(value_box(
                            &format!("db-user-{i}"),
                            Some(t(cx, "hub-db-user")),
                            db.username.clone(),
                            &c,
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .gap(px(6.))
                                .child(col_head(t(cx, "hub-db-password"), &c))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .h(px(34.))
                                        .px(px(10.))
                                        .rounded(px(8.))
                                        .bg(c.bg)
                                        .border_1()
                                        .border_color(c.border)
                                        .text_color(c.muted)
                                        .child(icon(IconName::EyeOff, 13., c.muted))
                                        .child(
                                            div().truncate().text_size(px(12.)).child(t(cx, "hub-db-password-panel")),
                                        ),
                                ),
                        ),
                )
                .child(value_box(&format!("db-jdbc-{i}"), Some("JDBC".into()), jdbc, &c, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(c.subtle)
                        .child(icon(IconName::Lock, 13., c.subtle))
                        .child(t(cx, "hub-db-password-note")),
                ),
        );
    }
    page_wrap(content)
}

fn panel_server_url(p: &Entity<PanelPage>, cx: &App) -> String {
    let conn = p.read(cx).conn;
    let server = p.read(cx).server_id.clone();
    let base = HubModel::existing(cx)
        .and_then(|h| h.read(cx).connection(conn).cloned())
        .and_then(|c| match c.target {
            ConnectionTarget::Panel { url, .. } => Some(url),
            ConnectionTarget::Rcon { .. } => None,
        })
        .unwrap_or_default();
    format!("{base}server/{server}")
}

// ---------------------------------------------------------------------------
// Schedules

fn cron_text(c: &ScheduleCron) -> String {
    format!("{} {} {} {} {}", c.minute, c.hour, c.day_of_month, c.month, c.day_of_week)
}

/// Plain-language reading of the common cron shapes ("Every day at 04:00", "Every 30 minutes").
fn cron_human(c: &ScheduleCron, cx: &App) -> Option<SharedString> {
    let every_day = c.day_of_month == "*" && c.month == "*" && c.day_of_week == "*";
    if every_day && let (Ok(m), Ok(h)) = (c.minute.parse::<u32>(), c.hour.parse::<u32>()) {
        return Some(ta(cx, "hub-cron-daily", crate::args![("time", format!("{h:02}:{m:02}"))]));
    }
    if every_day
        && c.hour == "*"
        && let Some(n) = c.minute.strip_prefix("*/").and_then(|n| n.parse::<i64>().ok())
    {
        return Some(ta(cx, "hub-cron-minutes", crate::args![("count", n)]));
    }
    if every_day && c.minute.parse::<u32>().is_ok() && c.hour == "*" {
        return Some(t(cx, "hub-cron-hourly"));
    }
    None
}

fn schedules(p: &Entity<PanelPage>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let load = p.read(cx).data.schedules.clone();
    let list = load.ready().cloned().unwrap_or_default();
    let selected = p.read(cx).data.selected_schedule.min(list.len().saturating_sub(1));
    let url = panel_server_url(p, cx) + "/schedules";
    let head = div()
        .flex()
        .items_center()
        .child(div().flex_1().child(section_head(t(cx, "hub-tab-schedules"), Some(t(cx, "hub-schedules-desc")), &c)))
        .child(btn(
            "hub-schedules-open",
            ButtonKind::Secondary,
            Some(IconName::ExternalLink),
            t(cx, "hub-manage-in-panel"),
            cx,
            move |_, _, cx| cx.open_url(&url),
        ));
    let content = div().flex().flex_col().gap(px(14.)).child(head);
    if let Some(b) = load_body(&load, cx) {
        return page_wrap(content.child(b));
    }
    if list.is_empty() {
        return page_wrap(
            content.child(card(&c).p(px(24.)).items_center().text_color(c.muted).child(t(cx, "hub-schedules-empty"))),
        );
    }
    let cards: Vec<AnyElement> = list
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let active = i == selected;
            let p2 = p.clone();
            let next: Option<SharedString> = if !s.is_active {
                Some(t(cx, "hub-schedule-paused"))
            } else {
                s.next_run_at
                    .as_deref()
                    .map(|n| ta(cx, "hub-schedule-next", crate::args![("when", super::when(n, false, cx).to_string())]))
            };
            let human = cron_human(&s.cron, cx).map(|h| format!(" · {h}")).unwrap_or_default();
            activatable(
                div()
                    .id(("hub-schedule", i))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(if active { c.accent } else { c.border })
                    .cursor_pointer()
                    .child(icon(IconName::CalendarClock, 16., if s.is_active { c.accent } else { c.muted }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(s.name.clone()))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c.muted)
                                    .truncate()
                                    .child(format!("{}{human}", cron_text(&s.cron))),
                            )
                            .when_some(next, |d, n| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .text_size(px(11.))
                                        .text_color(c.subtle)
                                        .child(icon(
                                            if s.is_active { IconName::Clock } else { IconName::Pause },
                                            11.,
                                            c.subtle,
                                        ))
                                        .child(n),
                                )
                            }),
                    )
                    .child(div().opacity(0.8).child(Switch::new(("hub-schedule-active", i)).checked(s.is_active))),
                cx,
                move |_, _, cx| {
                    p2.update(cx, |s, cx| {
                        s.data.selected_schedule = i;
                        cx.notify();
                    })
                },
            )
            .into_any_element()
        })
        .collect();
    let detail = list.get(selected).map(|s| schedule_detail(s, cx));
    page_wrap(
        content.child(
            div()
                .flex()
                .items_start()
                .gap(px(16.))
                .child(div().flex().flex_col().gap(px(8.)).w(px(420.)).flex_none().children(cards))
                .when_some(detail, |d, x| d.child(x)),
        ),
    )
}

fn schedule_detail(s: &Schedule, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let last: SharedString = match &s.last_run_at {
        Some(l) => ta(cx, "hub-schedule-last", crate::args![("when", super::when(l, false, cx).to_string())]),
        None => t(cx, "hub-schedule-never"),
    };
    let field = |label: &str, value: &str, cx: &App| {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(4.))
            .p(px(10.))
            .rounded(px(8.))
            .bg(c.bg)
            .border_1()
            .border_color(c.border)
            .child(div().text_size(px(11.)).text_color(c.muted).child(t(cx, label)))
            .child(mono(value.to_owned(), cx).text_size(px(14.)))
    };
    let tasks: Vec<AnyElement> = s
        .tasks()
        .iter()
        .enumerate()
        .map(|(i, task)| {
            let (glyph, label) = match task.action.as_str() {
                "power" => (IconName::RotateCcw, t(cx, "hub-task-power")),
                "backup" => (IconName::Archive, t(cx, "hub-task-backup")),
                _ => (IconName::SquareTerminal, t(cx, "hub-task-command")),
            };
            let payload = match (task.action.as_str(), task.payload.as_str()) {
                ("power", "restart") => t(cx, "hub-power-restart").to_string(),
                ("power", "start") => t(cx, "hub-power-start").to_string(),
                ("power", "stop") => t(cx, "hub-power-stop").to_string(),
                ("power", "kill") => t(cx, "hub-power-kill").to_string(),
                (_, p) => p.to_owned(),
            };
            let offset = if task.time_offset == 0 {
                t(cx, "hub-task-immediately")
            } else {
                ta(cx, "hub-task-after", crate::args![("seconds", i64::from(task.time_offset))])
            };
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(10.))
                .border_t_1()
                .border_color(c.border)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(22.))
                        .rounded(px(11.))
                        .bg(c.surface3)
                        .text_size(px(11.))
                        .text_color(c.muted)
                        .child((i + 1).to_string()),
                )
                .child(icon(glyph, 15., c.muted))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(12.)).text_color(c.muted).child(label))
                        .child(div().truncate().child(payload)),
                )
                .child(super::meta_chip(Some(IconName::Timer), offset, c.muted, &c))
                .into_any_element()
        })
        .collect();
    card(&c)
        .flex_1()
        .min_w_0()
        .p(px(18.))
        .gap(px(14.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(s.name.clone()))
                .child(div().text_size(px(12.)).text_color(c.muted).child(last)),
        )
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(field("hub-cron-minute", &s.cron.minute, cx))
                .child(field("hub-cron-hour", &s.cron.hour, cx))
                .child(field("hub-cron-day", &s.cron.day_of_month, cx))
                .child(field("hub-cron-month", &s.cron.month, cx))
                .child(field("hub-cron-weekday", &s.cron.day_of_week, cx)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(crate::ui::kit::check_box(s.only_when_online, &c))
                .child(t(cx, "hub-schedule-only-online")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    div().pb(px(6.)).child(col_head(
                        ta(cx, "hub-schedule-tasks", crate::args![("count", s.tasks().len() as i64)]),
                        &c,
                    )),
                )
                .children(tasks),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Network

fn network(p: &Entity<PanelPage>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let load = p.read(cx).data.allocations.clone();
    let limit = p.read(cx).server.as_ref().map(|s| s.feature_limits.allocations).unwrap_or(0);
    let list = load.ready().cloned().unwrap_or_default();
    let desc = ta(cx, "hub-network-desc", crate::args![("used", list.len() as i64), ("limit", i64::from(limit))]);
    let content = div().flex().flex_col().gap(px(14.)).child(section_head(t(cx, "hub-network-title"), Some(desc), &c));
    if let Some(b) = load_body(&load, cx) {
        return page_wrap(content.child(b));
    }
    let header = div()
        .flex()
        .items_center()
        .h(px(34.))
        .px(px(16.))
        .border_b_1()
        .border_color(c.border)
        .child(div().w(px(300.)).child(col_head(t(cx, "hub-col-address"), &c)))
        .child(div().w(px(96.)).child(col_head(t(cx, "hub-col-port"), &c)))
        .child(div().flex_1().child(col_head(t(cx, "hub-col-notes"), &c)))
        .child(div().w(px(220.)));
    let rows: Vec<AnyElement> = list
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let alias = a.ip_alias.clone().filter(|x| !x.is_empty());
            let rcon_port = a.port == hermes_servers::rcon::DEFAULT_PORT
                || a.notes.as_deref().is_some_and(|n| n.to_lowercase().contains("rcon"));
            let address = format!("{}:{}", alias.clone().unwrap_or_else(|| a.ip.clone()), a.port);
            let notes: SharedString =
                if rcon_port { t(cx, "hub-alloc-rcon-warning") } else { a.notes.clone().unwrap_or_default().into() };
            div()
                .flex()
                .items_center()
                .h(px(56.))
                .px(px(16.))
                .when(i > 0, |d| d.border_t_1().border_color(c.border))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(300.))
                        .child(div().child(alias.clone().unwrap_or_else(|| a.ip.clone())))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(if alias.is_some() {
                            SharedString::from(a.ip.clone())
                        } else {
                            t(cx, "hub-alloc-no-alias")
                        })),
                )
                .child(div().w(px(96.)).font_weight(FontWeight::SEMIBOLD).child(a.port.to_string()))
                .child(
                    div().flex_1().pr(px(16.)).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(c.bg)
                            .border_1()
                            .border_color(c.border)
                            .text_color(if rcon_port { c.warning } else { c.text })
                            .when(rcon_port, |d| d.child(icon(IconName::TriangleAlert, 14., c.warning)))
                            .child(div().truncate().child(notes)),
                    ),
                )
                .child(
                    div()
                        .w(px(220.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .when(a.is_default, |d| {
                            d.child(
                                super::meta_chip(Some(IconName::Star), t(cx, "hub-alloc-primary"), c.accent, &c)
                                    .bg(c.accent_soft),
                            )
                        })
                        .when(rcon_port, |d| {
                            let (host, port) = (a.ip.clone(), a.port);
                            d.child(btn(
                                ("hub-alloc-rcon", i),
                                ButtonKind::Ghost,
                                None,
                                t(cx, "hub-alloc-connect-rcon"),
                                cx,
                                move |this, w, cx| super::open_add_rcon(this, &host, port, w, cx),
                            ))
                        })
                        .child(copy_icon(("hub-alloc-copy", i), address, &c)),
                )
                .into_any_element()
        })
        .collect();
    let primary = list.iter().find(|a| a.is_default).cloned();
    let srv = primary.as_ref().and_then(|a| a.ip_alias.clone().filter(|x| !x.is_empty()).map(|alias| (alias, a.port)));
    let banner = srv.map(|(alias, port)| {
        let record = format!("_minecraft._tcp.{alias}. 3600 IN SRV 0 5 {port} {alias}.");
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(c.accent_soft)
            .border_1()
            .border_color(c.accent.opacity(0.35))
            .child(icon(IconName::Globe, 16., c.accent))
            .child(div().flex_1().text_size(px(12.)).child(ta(
                cx,
                "hub-srv-note",
                crate::args![("domain", alias.clone()), ("port", port.to_string())],
            )))
            .child(btn(
                "hub-copy-srv",
                ButtonKind::Ghost,
                Some(IconName::Copy),
                t(cx, "hub-copy-srv"),
                cx,
                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(record.clone())),
            ))
    });
    page_wrap(
        content.child(card(&c).overflow_hidden().child(header).children(rows)).when_some(banner, |d, b| d.child(b)),
    )
}

// ---------------------------------------------------------------------------
// Startup

fn startup(p: &Entity<PanelPage>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let load = p.read(cx).data.startup.clone();
    if let Some(b) = load_body(&load, cx) {
        return page_wrap(b);
    }
    let Some(st) = load.ready().cloned() else { return div().into_any_element() };
    let (inputs, states, changed) = {
        let d = &p.read(cx).data;
        (d.var_inputs.clone(), d.var_state.clone(), d.changed_vars.clone())
    };
    let image = st.docker_images.iter().next().map(|(k, v)| (k.clone(), v.clone()));
    let command = st.startup_command.clone();
    let top = div()
        .flex()
        .gap(px(16.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(8.))
                .child(section_head(t(cx, "hub-startup-command"), Some(t(cx, "hub-startup-command-desc")), &c))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_h(px(42.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .bg(c.surface)
                        .border_1()
                        .border_color(c.border)
                        .child(div().flex_1().min_w_0().child(mono(command.clone(), cx)))
                        .child(copy_icon("hub-copy-startup", command, &c)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .w(px(360.))
                .flex_none()
                .gap(px(8.))
                .child(section_head(t(cx, "hub-startup-image"), Some(t(cx, "hub-startup-image-desc")), &c))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(42.))
                        .px(px(12.))
                        .rounded(px(10.))
                        .bg(c.surface)
                        .border_1()
                        .border_color(c.border)
                        .child(icon(IconName::Coffee, 15., c.muted))
                        .when_some(image, |d, (name, img)| {
                            d.child(div().font_weight(FontWeight::MEDIUM).child(name)).child(
                                div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(c.muted).child(img),
                            )
                        }),
                ),
        );
    let cards: Vec<AnyElement> = st
        .variables
        .iter()
        .map(|v| {
            let state = states.get(&v.env_variable).cloned();
            let badge: Option<AnyElement> = if !v.is_editable {
                Some(super::meta_chip(Some(IconName::Lock), t(cx, "hub-var-readonly"), c.muted, &c).into_any_element())
            } else {
                match state {
                    Some(VarState::Saved) => Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .text_color(c.success)
                            .child(icon(IconName::Check, 13., c.success))
                            .child(t(cx, "hub-var-saved"))
                            .into_any_element(),
                    ),
                    Some(VarState::Saving) => Some(crate::ui::widgets::spinner(13., c.muted)),
                    Some(VarState::Failed(e)) => Some(
                        div()
                            .text_size(px(12.))
                            .text_color(c.danger)
                            .max_w(px(220.))
                            .truncate()
                            .child(super::error_text(&e, cx))
                            .into_any_element(),
                    ),
                    None => None,
                }
            };
            let input: AnyElement = match inputs.get(&v.env_variable) {
                Some(i) => Input::new(i).disabled(!v.is_editable).into_any_element(),
                None => div().into_any_element(),
            };
            let desc = if v.is_editable {
                SharedString::from(v.description.clone())
            } else {
                ta(cx, "hub-var-readonly-desc", crate::args![("desc", v.description.clone())])
            };
            card(&c)
                .flex_1()
                .min_w(px(300.))
                .p(px(16.))
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(v.name.clone()))
                        .when_some(badge, |d, b| d.child(b)),
                )
                .child(input)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(12.))
                        .child(div().flex_1().min_w_0().truncate().text_color(c.muted).child(desc))
                        .child(mono(v.env_variable.clone(), cx).text_size(px(11.)).text_color(c.subtle)),
                )
                .into_any_element()
        })
        .collect();
    let mut grid = div().flex().flex_col().gap(px(12.));
    let mut it = cards.into_iter();
    loop {
        let (a, b) = (it.next(), it.next());
        match (a, b) {
            (Some(a), Some(b)) => grid = grid.child(div().flex().gap(px(12.)).child(a).child(b)),
            (Some(a), None) => {
                grid = grid.child(div().flex().gap(px(12.)).child(a).child(div().flex_1().min_w(px(300.))))
            }
            _ => break,
        }
    }
    let banner = (!changed.is_empty()).then(|| {
        let vars = changed.iter().cloned().collect::<Vec<_>>().join(", ");
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(16.))
            .py(px(12.))
            .rounded(px(10.))
            .bg(c.warning_soft)
            .border_1()
            .border_color(c.warning.opacity(0.6))
            .child(icon(IconName::RotateCcw, 16., c.warning))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "hub-restart-to-apply")))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(ta(
                        cx,
                        "hub-restart-to-apply-desc",
                        crate::args![("vars", vars)],
                    ))),
            )
            .child(btn(
                "hub-restart-now",
                ButtonKind::Secondary,
                Some(IconName::RotateCcw),
                t(cx, "hub-restart-now"),
                cx,
                |this, w, cx| {
                    if super::dialog::confirm_enabled(cx) {
                        super::dialog::ask(this, Dialog::Power(PowerSignal::Restart), w, cx);
                    } else {
                        super::panel::power(this, PowerSignal::Restart, cx);
                    }
                },
            ))
    });
    page_wrap(
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(top)
            .child(section_head(t(cx, "hub-startup-variables"), Some(t(cx, "hub-startup-variables-desc")), &c))
            .child(grid)
            .when_some(banner, |d, b| d.child(b)),
    )
}

// ---------------------------------------------------------------------------
// Settings

fn settings(
    app: &mut HermesApp,
    p: &Entity<PanelPage>,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let _ = app;
    let c = colors(cx);
    let model = HubModel::get(cx);
    let (conn, server_id, server) = {
        let s = p.read(cx);
        (s.conn, s.server_id.clone(), s.server.clone().unwrap_or_default())
    };
    let alias_input = p.read(cx).data.alias.clone();
    if !p.read(cx).data.alias_loaded {
        let current = model.read(cx).server_name(conn, &server);
        let ph = server.name.clone();
        alias_input.update(cx, |i, cx| {
            i.set_value(current, window, cx);
            i.set_placeholder(ph, window, cx);
        });
        p.update(cx, |s, _| s.data.alias_loaded = true);
    }
    let hidden = model.read(cx).prefs.is_hidden(&conn.to_string(), &server_id);
    let account = model.read(cx).panels.get(&conn).and_then(|v| v.account.clone()).unwrap_or_default();
    let flavor = model.read(cx).connection(conn).and_then(|c| match &c.target {
        ConnectionTarget::Panel { flavor, .. } => Some(*flavor),
        ConnectionTarget::Rcon { .. } => None,
    });
    let url = panel_server_url(p, cx);
    let sftp = format!("sftp://{}:{}", server.sftp_details.ip, server.sftp_details.port);
    let sftp_user =
        if account.is_empty() { server.identifier.clone() } else { format!("{account}.{}", server.identifier) };
    let (alias_save, sid) = (alias_input.clone(), server_id.clone());
    let local = card(&c)
        .p(px(18.))
        .gap(px(12.))
        .child(section_head(t(cx, "hub-settings-local"), Some(t(cx, "hub-settings-local-desc")), &c))
        .child(crate::ui::kit::field_label(t(cx, "hub-settings-alias"), &c))
        .child(div().flex().gap(px(10.)).child(div().flex_1().child(Input::new(&alias_input))).child(btn(
            "hub-alias-save",
            ButtonKind::Primary,
            Some(IconName::Check),
            t(cx, "action-save"),
            cx,
            move |_, _, cx| {
                let name = alias_save.read(cx).value().to_string();
                let (k, s) = (conn.to_string(), sid.clone());
                HubModel::get(cx).update(cx, |h, cx| h.update_prefs(cx, |p| p.set_alias(&k, &s, &name)));
            },
        )))
        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-settings-alias-desc")))
        .child(
            crate::ui::kit::setting_row(
                t(cx, "hub-settings-hide"),
                Some(t(cx, "hub-settings-hide-desc")),
                toggle_switch("hub-hide-server").checked(hidden).on_click(move |on, _, cx| {
                    let (k, s, on) = (conn.to_string(), server_id.clone(), *on);
                    HubModel::get(cx).update(cx, |h, cx| h.update_prefs(cx, |p| p.set_hidden(&k, &s, on)));
                }),
                &c,
            )
            .border_b_0(),
        );
    let open_url = url.clone();
    let sftp_open = sftp.clone();
    let right = div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .w(px(440.))
        .flex_none()
        .child(
            card(&c)
                .p(px(18.))
                .gap(px(12.))
                .child(section_head(t(cx, "hub-sftp"), Some(t(cx, "hub-sftp-desc")), &c))
                .child(value_box("sftp-addr", Some(t(cx, "hub-db-address")), sftp, &c, cx))
                .child(value_box("sftp-user", Some(t(cx, "hub-db-user")), sftp_user, &c, cx))
                .child(div().flex().child(btn(
                    "hub-sftp-open",
                    ButtonKind::Secondary,
                    Some(IconName::ExternalLink),
                    t(cx, "hub-sftp-open"),
                    cx,
                    move |_, _, cx| cx.open_url(&sftp_open),
                ))),
        )
        .child(
            card(&c)
                .p(px(18.))
                .gap(px(10.))
                .child(section_head(t(cx, "hub-info"), Some(t(cx, "hub-info-desc")), &c))
                .child(info_row(t(cx, "hub-info-node"), server.node.clone(), &c))
                .child(info_row(t(cx, "hub-info-id"), server.uuid.clone(), &c))
                .child(info_row(t(cx, "hub-info-identifier"), server.identifier.clone(), &c))
                .child(div().flex().child(btn(
                    "hub-open-panel-settings",
                    ButtonKind::Secondary,
                    Some(IconName::ExternalLink),
                    ta(
                        cx,
                        "hub-open-in-flavor",
                        crate::args![("panel", flavor.map(hub::flavor_label).unwrap_or("Pterodactyl"))],
                    ),
                    cx,
                    move |_, _, cx| cx.open_url(&open_url),
                ))),
        );
    page_wrap(
        div()
            .flex()
            .items_start()
            .gap(px(16.))
            .child(div().flex().flex_col().flex_1().min_w_0().gap(px(16.)).child(local))
            .child(right),
    )
}

fn info_row(label: SharedString, value: String, c: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .text_size(px(12.))
        .child(div().flex_1().text_color(c.muted).child(label))
        .child(div().truncate().child(value))
}
