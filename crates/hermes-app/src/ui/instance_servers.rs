//! Instance → Servers tab (prototype frame 05): `servers.dat` list with ping, add/edit/remove,
//! drag to reorder, auto-join, import from another `servers.dat` and the sandbox network policy note.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, Image, ImageFormat, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, img, px,
};
use hermes_core::sandbox::NetworkPolicy;
use hermes_instance::{MergeReport, ServerEntry, ServerList, TexturePolicy};

use crate::app::{HermesApp, InstanceTab, Route, click};
use crate::i18n::{I18n, t, ta};
use crate::model::InstanceVm;
use crate::services::servers::{self as svc, PingState, ServerVm};
use crate::services::{AppModels, user_error};
use crate::theme::colors;
use crate::ui::instance::running_lock_banner;
use crate::ui::instance_settings::SettingsSubPage;
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, button, icon, icon_button};

/// Fixed row height (level list, design system §1.5); every cell is vertically centered.
const ROW_HEIGHT: f32 = 64.;
const ICON_SIZE: f32 = 40.;

/// Editor of the selected (or new) server.
pub struct ServerEditor {
    /// `None` = adding a new server.
    pub index: Option<usize>,
    pub name: Entity<InputState>,
    pub address: Entity<InputState>,
    pub textures: TexturePolicy,
    pub auto_join: bool,
}

pub struct ServersState {
    pub instance_id: String,
    pub servers: Vec<ServerVm>,
    /// The raw list (keeps unknown NBT fields when saving). `None` in mock mode.
    list: Option<ServerList>,
    pub ping: HashMap<String, PingState>,
    pub loaded: bool,
    pub editor: Option<ServerEditor>,
    pub address_error: Option<SharedString>,
    tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
}

impl ServersState {
    fn new() -> Self {
        Self {
            instance_id: String::new(),
            servers: Vec::new(),
            list: None,
            ping: HashMap::new(),
            loaded: false,
            editor: None,
            address_error: None,
            tasks: Vec::new(),
            _subs: Vec::new(),
        }
    }

    fn ensure(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        if self.instance_id == inst.id {
            return;
        }
        self.instance_id = inst.id.clone();
        self.servers.clear();
        self.list = None;
        self.ping.clear();
        self.editor = None;
        self.loaded = false;
        self.tasks.clear();
        let Some(game) = inst.game_dir() else {
            for (s, p) in svc::mock() {
                self.ping.insert(s.address.clone(), p);
                self.servers.push(s);
            }
            self.loaded = true;
            let (id, servers) = (self.instance_id.clone(), self.servers.clone());
            cx.defer(move |cx| svc::cache_servers(&id, &servers, cx));
            return;
        };
        let id = self.instance_id.clone();
        let task = crate::rt::spawn_blocking(cx, move || svc::load(&game));
        self.tasks.push(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.instance_id != id {
                    return;
                }
                s.loaded = true;
                match result {
                    Ok(Ok(list)) => {
                        s.servers = list.servers.iter().map(ServerVm::from_entry).collect();
                        s.list = Some(list);
                        svc::cache_servers(&id, &s.servers, cx);
                        s.refresh_status(cx);
                    }
                    Ok(Err(e)) => {
                        let err = user_error(&e);
                        AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                    }
                    Err(e) => tracing::warn!("servers task failed: {e}"),
                }
                cx.notify();
            });
        }));
    }

    /// Pings every server (concurrently, on tokio).
    pub fn refresh_status(&mut self, cx: &mut Context<Self>) {
        if self.list.is_none() {
            return; // mock statuses stay
        }
        for s in self.servers.clone() {
            let address = s.address.clone();
            self.ping.insert(address.clone(), PingState::Pending);
            let task = crate::rt::spawn(cx, svc::ping_address(address.clone()));
            self.tasks.push(cx.spawn(async move |this, cx| {
                let state = task.await.unwrap_or(PingState::Offline);
                let _ = this.update(cx, |s, cx| {
                    s.ping.insert(address, state);
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn open_editor(
        &mut self,
        index: Option<usize>,
        auto_join: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, address, textures) = match index.and_then(|i| self.servers.get(i)) {
            Some(s) => (s.name.clone(), s.address.clone(), s.textures),
            None => (String::new(), String::new(), TexturePolicy::Prompt),
        };
        let auto = auto_join.is_some_and(|a| !address.is_empty() && a == address);
        let name_in = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let addr_in = cx.new(|cx| InputState::new(window, cx).default_value(address));
        let sub = cx.subscribe(&addr_in, |s, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let v = input.read(cx).value().to_string();
                s.address_error = svc::validate_address(&v).err().map(|m| cx.global::<I18n>().message(&m).into());
                cx.notify();
            }
        });
        self._subs = vec![sub];
        self.address_error = None;
        self.editor = Some(ServerEditor { index, name: name_in, address: addr_in, textures, auto_join: auto });
        cx.notify();
    }

    /// Adds the servers of a `servers.dat` picked by the user (the game's own format: from the
    /// official launcher, another launcher or instance). Servers already in the list (same
    /// address) are skipped; the rest keep their name, icon and resource pack policy.
    fn import_file(&mut self, inst: &InstanceVm, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let task = crate::rt::spawn_blocking(cx, move || ServerList::load_file(&path));
        let inst = inst.clone();
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                let toasts = AppModels::get(cx).toasts.clone();
                match r {
                    Ok(Ok(other)) => {
                        if s.list.is_none() {
                            return;
                        }
                        let mut report = MergeReport::default();
                        if !other.servers.is_empty() {
                            s.commit(&inst, |l| report = l.merge(&other), cx);
                        }
                        if report.added > 0 {
                            s.refresh_status(cx);
                        }
                        let msg = if other.servers.is_empty() {
                            hermes_core::Message::new("servers-import-empty")
                        } else {
                            hermes_core::Message::new("servers-import-done")
                                .arg("added", report.added as u64)
                                .arg("duplicates", report.duplicates as u64)
                        };
                        toasts.update(cx, |t, cx| t.info(msg, cx));
                    }
                    Ok(Err(e)) => {
                        let err = user_error(&e);
                        toasts.update(cx, |t, cx| t.error(&err, cx));
                    }
                    Err(e) => tracing::warn!("servers import task failed: {e}"),
                }
            });
        }));
    }

    /// Applies a change to the list and saves `servers.dat` (refused while the game runs).
    fn commit(&mut self, inst: &InstanceVm, f: impl FnOnce(&mut ServerList), cx: &mut Context<Self>) {
        let (Some(list), Some(dir), Some(game)) = (self.list.as_mut(), inst.dir.clone(), inst.game_dir()) else {
            return;
        };
        f(list);
        self.servers = list.servers.iter().map(ServerVm::from_entry).collect();
        svc::cache_servers(&self.instance_id, &self.servers, cx);
        let snapshot = list.clone();
        let task = crate::rt::spawn_blocking(cx, move || svc::save(&snapshot, &dir, &game));
        self.tasks.push(cx.spawn(async move |_, cx| {
            if let Ok(Err(e)) = task.await {
                let err = user_error(&e);
                cx.update(|cx| AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx)));
            }
        }));
        cx.notify();
    }
}

/// Payload while dragging a server row.
#[derive(Clone)]
pub struct DraggedServer {
    pub index: usize,
    pub name: SharedString,
}

pub struct ServerDragPreview(SharedString);

impl Render for ServerDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        div()
            .px(px(12.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(c.surface2)
            .border_1()
            .border_color(c.accent)
            .child(self.0.clone())
    }
}

/// The official launcher's game folder, where its `servers.dat` lives (start folder of the
/// "Import" dialog).
fn official_minecraft_dir() -> Option<std::path::PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join(".minecraft"))
    } else {
        let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
        Some(if cfg!(target_os = "macos") {
            home.join("Library/Application Support/minecraft")
        } else {
            home.join(".minecraft")
        })
    }
}

fn server_icon(icon_png: Option<&Arc<Vec<u8>>>, size: f32, cx: &App) -> AnyElement {
    let c = colors(cx);
    match icon_png {
        Some(bytes) => div()
            .flex_none()
            .size(px(size))
            .rounded(px(8.))
            .overflow_hidden()
            .child(img(Arc::new(Image::from_bytes(ImageFormat::Png, bytes.as_ref().clone()))).size(px(size)))
            .into_any_element(),
        None => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded(px(8.))
            .bg(c.surface3)
            .child(icon(IconName::Server, size * 0.5, c.muted))
            .into_any_element(),
    }
}

impl HermesApp {
    pub fn render_servers_tab(
        &mut self,
        inst: &InstanceVm,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let st = self.screen::<ServersState>(cx, |cx| cx.new(|_| ServersState::new()));
        st.update(cx, |s, cx| s.ensure(inst, cx));
        let locked = AppModels::get(cx).sessions.read(cx).is_running(&inst.id) || inst.read_only;
        let auto_join = inst.config.as_ref().and_then(|c| c.launch.auto_join_server.clone());
        let (servers, ping, loaded, has_editor, selected) = {
            let s = st.read(cx);
            (s.servers.clone(), s.ping.clone(), s.loaded, s.editor.is_some(), s.editor.as_ref().and_then(|e| e.index))
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, s) in servers.iter().enumerate() {
            rows.push(self.render_server_row(
                inst,
                &st,
                i,
                s,
                ping.get(&s.address),
                selected == Some(i),
                auto_join.as_deref(),
                locked,
                cx,
            ));
        }
        if loaded && servers.is_empty() {
            rows.push(div().p(px(20.)).text_color(c.muted).child(t(cx, "servers-empty")).into_any_element());
        }
        let policy = inst.config.as_ref().map(|c| c.sandbox.resolve().network).unwrap_or(NetworkPolicy::ServerList);
        let policy_text = match policy {
            NetworkPolicy::ServerList => t(cx, "servers-policy-list"),
            NetworkPolicy::AllowAll => t(cx, "servers-policy-all"),
            NetworkPolicy::Blocked => t(cx, "servers-policy-blocked"),
        };
        let st_add = st.clone();
        let st_refresh = st.clone();
        let st_import = st.clone();
        let inst_import = inst.clone();
        let auto_for_add = auto_join.clone();
        let iid = inst.id.clone();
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
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "servers-title")))
                    .child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "servers-synced")))
                    .child(div().flex_1())
                    .child(
                        button(
                            "servers-refresh",
                            ButtonKind::Ghost,
                            Some(IconName::RefreshCw),
                            t(cx, "servers-refresh"),
                            false,
                            cx,
                        )
                        .on_click(move |_, _, cx| st_refresh.update(cx, |s, cx| s.refresh_status(cx))),
                    )
                    .child({
                        let b = button(
                            "servers-import",
                            ButtonKind::Secondary,
                            Some(IconName::FileDown),
                            t(cx, "servers-import"),
                            false,
                            cx,
                        )
                        .tooltip({
                            let tip = t(cx, "servers-import-tip");
                            move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                        });
                        if locked {
                            b.opacity(0.5).cursor_default()
                        } else {
                            let (title, filter) = (
                                t(cx, "servers-import-dialog").to_string(),
                                t(cx, "servers-import-filter").to_string(),
                            );
                            b.on_click(move |_, _, cx| {
                                let (st, inst, title, filter) =
                                    (st_import.clone(), inst_import.clone(), title.clone(), filter.clone());
                                cx.spawn(async move |cx| {
                                    let mut dlg = rfd::AsyncFileDialog::new()
                                        .set_title(title)
                                        .add_filter(filter, &["dat", "dat_old"]);
                                    if let Some(d) = official_minecraft_dir().filter(|d| d.is_dir()) {
                                        dlg = dlg.set_directory(d);
                                    }
                                    let Some(f) = dlg.pick_file().await else { return };
                                    let path = f.path().to_path_buf();
                                    cx.update(|cx| st.update(cx, |s, cx| s.import_file(&inst, path, cx)));
                                })
                                .detach();
                            })
                        }
                    })
                    .child(
                        button(
                            "servers-add",
                            ButtonKind::Primary,
                            Some(IconName::Plus),
                            t(cx, "servers-add"),
                            false,
                            cx,
                        )
                        .when(!locked, |b| {
                            b.on_click(cx.listener(move |_, _, window, cx| {
                                st_add.update(cx, |s, cx| s.open_editor(None, auto_for_add.as_deref(), window, cx))
                            }))
                        }),
                    ),
            )
            .children(rows)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .bg(c.success_soft)
                    .child(icon(IconName::ShieldCheck, 15., c.success))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).child(policy_text))
                    .child(
                        div()
                            .id("servers-policy-change")
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(c.surface2))
                            .child(icon(IconName::SlidersHorizontal, 14., c.text))
                            .child(t(cx, "action-change"))
                            .on_click(click(cx, move |this, _, cx| {
                                this.instance_settings_page = SettingsSubPage::Sandbox;
                                this.replace_route(Route::Instance { id: iid.clone(), tab: InstanceTab::Settings }, cx);
                            })),
                    ),
            );
        let editor = has_editor.then(|| self.render_server_editor(inst, &st, locked, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .px(px(28.))
            .py(px(18.))
            .when_some(running_lock_banner(&inst.id, cx), |d, b| d.child(b))
            .child(div().flex().items_start().gap(px(16.)).child(list).when_some(editor, |d, e| d.child(e)))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_server_row(
        &self,
        inst: &InstanceVm,
        st: &Entity<ServersState>,
        i: usize,
        s: &ServerVm,
        ping: Option<&PingState>,
        selected: bool,
        auto_join: Option<&str>,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let i18n = cx.global::<I18n>();
        let (players, latency, motd, favicon) = match ping {
            Some(PingState::Online { players, latency_ms, motd, favicon, .. }) => (
                Some(format!("{}/{}", i18n.number(players.0 as f64, 0), i18n.number(players.1 as f64, 0))),
                latency_ms.map(|ms| format!("{ms} ms")),
                svc::motd_lines(motd),
                favicon.clone(),
            ),
            _ => (None, None, Vec::new(), None),
        };
        let offline = matches!(ping, Some(PingState::Offline));
        let pending = matches!(ping, Some(PingState::Pending) | None);
        let icon_src = favicon.or_else(|| s.icon.clone());
        let st_sel = st.clone();
        let st_drop = st.clone();
        let inst_drop = inst.clone();
        let auto = auto_join.map(str::to_owned);
        let address = s.address.clone();
        let iid = inst.id.clone();
        let is_auto = auto_join == Some(s.address.as_str());
        div()
            .id(("server-row", i))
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
            .on_click(cx.listener(move |_, _, window, cx| {
                st_sel.update(cx, |s, cx| s.open_editor(Some(i), auto.as_deref(), window, cx))
            }))
            .drag_over::<DraggedServer>(move |st, _, _, _| st.border_color(c.accent))
            .on_drop(move |d: &DraggedServer, _, cx| {
                let from = d.index;
                if from != i {
                    st_drop.update(cx, |s, cx| {
                        s.commit(
                            &inst_drop,
                            |l| {
                                l.move_item(from, i);
                            },
                            cx,
                        )
                    });
                }
            })
            .child(div().id(("server-grip", i)).cursor_grab().child(icon(IconName::GripVertical, 15., c.subtle)).when(
                !locked,
                |d| {
                    d.on_drag(DraggedServer { index: i, name: s.name.clone().into() }, |d, _, _, cx| {
                        cx.new(|_| ServerDragPreview(d.name.clone()))
                    })
                },
            ))
            .child(server_icon(icon_src.as_ref(), ICON_SIZE, cx))
            // Identity: name (+ auto-join pill) over the address, centered as a block.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .flex_1()
                    .min_w_0()
                    .max_w(px(260.))
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .h(px(20.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(s.name.clone()),
                            )
                            .when(is_auto, |d| {
                                d.child(crate::ui::kit::pill(t(cx, "servers-auto-join-tag"), c.accent, c.accent_soft))
                            }),
                    )
                    .child(
                        crate::ui::kit::mono(s.address.clone(), cx)
                            .min_w_0()
                            .truncate()
                            .line_height(px(16.))
                            .text_color(c.subtle),
                    ),
            )
            // MOTD: its own column, centering padding removed, up to two lines.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .flex_1()
                    .min_w_0()
                    .h(px(40.))
                    .pl(px(12.))
                    .border_l_1()
                    .border_color(c.border)
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .map(|d| {
                        if motd.is_empty() {
                            d.child(div().line_height(px(16.)).text_color(c.subtle).child("—"))
                        } else {
                            d.children(
                                motd.into_iter().map(|l| div().min_w_0().truncate().line_height(px(16.)).child(l)),
                            )
                        }
                    }),
            )
            .child(div().flex().flex_col().justify_center().items_end().gap(px(2.)).w(px(96.)).text_size(px(12.)).map(
                |d| {
                    if offline {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(c.danger)
                                .child(icon(IconName::WifiOff, 13., c.danger))
                                .child(t(cx, "servers-offline")),
                        )
                    } else if pending {
                        d.child(div().text_color(c.subtle).child(t(cx, "servers-pinging")))
                    } else {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(c.muted)
                                .child(icon(IconName::Users, 13., c.muted))
                                .child(players.unwrap_or_default()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(c.subtle)
                                .child(icon(IconName::SignalHigh, 12., c.subtle))
                                .child(latency.unwrap_or_default()),
                        )
                    }
                },
            ))
            .child(
                button(
                    ("server-join", i),
                    ButtonKind::Secondary,
                    Some(IconName::LogIn),
                    t(cx, "servers-join"),
                    true,
                    cx,
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let opts =
                        crate::services::launch::LaunchOptions { server: Some(address.clone()), ..Default::default() };
                    AppModels::get(cx).sessions.update(cx, |s, cx| s.play(&iid, opts, cx));
                }),
            )
            .into_any_element()
    }

    fn render_server_editor(
        &self,
        inst: &InstanceVm,
        st: &Entity<ServersState>,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let (index, name_in, addr_in, textures, auto_join, error) = {
            let s = st.read(cx);
            let Some(e) = s.editor.as_ref() else { return div().into_any_element() };
            (e.index, e.name.clone(), e.address.clone(), e.textures, e.auto_join, s.address_error.clone())
        };
        let ping = index.and_then(|i| {
            let s = st.read(cx);
            s.servers.get(i).and_then(|sv| s.ping.get(&sv.address).cloned().map(|p| (sv.clone(), p)))
        });
        let label = |text: SharedString| div().text_size(px(12.)).text_color(c.muted).child(text);
        let tex_opts = [
            (TexturePolicy::Prompt, t(cx, "servers-textures-prompt")),
            (TexturePolicy::Enabled, t(cx, "servers-textures-enabled")),
            (TexturePolicy::Disabled, t(cx, "servers-textures-disabled")),
        ];
        let st_tex = st.clone();
        let tex = crate::ui::widgets::segmented_entity(
            "server-textures",
            tex_opts.iter().map(|(p, l)| (l.clone(), *p == textures)).collect(),
            cx,
            move |i, cx| {
                let p = [TexturePolicy::Prompt, TexturePolicy::Enabled, TexturePolicy::Disabled][i];
                st_tex.update(cx, |s, cx| {
                    if let Some(e) = s.editor.as_mut() {
                        e.textures = p;
                    }
                    cx.notify();
                });
            },
        );
        let st_close = st.clone();
        let st_save = st.clone();
        let st_remove = st.clone();
        let st_auto = st.clone();
        let inst_save = inst.clone();
        let inst_remove = inst.clone();
        let can_save = !locked && error.is_none();
        div()
            .id("server-editor")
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
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(if index.is_some() {
                        t(cx, "servers-edit")
                    } else {
                        t(cx, "servers-add")
                    }))
                    .child(icon_button("server-editor-close", IconName::X, 26., false, cx).on_click(
                        move |_, _, cx| {
                            st_close.update(cx, |s, cx| {
                                s.editor = None;
                                cx.notify();
                            })
                        },
                    )),
            )
            .when_some(ping, |d, (sv, p)| {
                let detail = match &p {
                    PingState::Online { version, protocol, .. } => ta(
                        cx,
                        "servers-version-protocol",
                        crate::args![("version", version.clone()), ("protocol", i64::from(*protocol))],
                    ),
                    PingState::Offline => t(cx, "servers-offline"),
                    PingState::Pending => t(cx, "servers-pinging"),
                };
                let fav = match &p {
                    PingState::Online { favicon, .. } => favicon.clone(),
                    _ => None,
                }
                .or(sv.icon.clone());
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(c.surface2)
                        .child(server_icon(fav.as_ref(), 44., cx))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(sv.name.clone()))
                                .child(div().truncate().text_size(px(12.)).text_color(c.muted).child(detail)),
                        ),
                )
            })
            .child(label(t(cx, "servers-field-name")))
            .child(Input::new(&name_in).disabled(locked))
            .child(label(t(cx, "servers-field-address")))
            .child(Input::new(&addr_in).disabled(locked).prefix(icon(IconName::Globe, 14., c.muted)))
            .child(match &error {
                Some(e) => div().text_size(px(12.)).text_color(c.danger).child(e.clone()),
                None => div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "servers-address-hint")),
            })
            .child(label(t(cx, "servers-field-textures")))
            .child(tex)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .pt(px(4.))
                    .child(
                        toggle_switch("server-auto-join")
                            .checked(auto_join)
                            .disabled(locked || inst.read_only)
                            .on_click(move |on, _, cx| {
                                let on = *on;
                                st_auto.update(cx, |s, cx| {
                                    if let Some(e) = s.editor.as_mut() {
                                        e.auto_join = on;
                                    }
                                    cx.notify();
                                })
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).child(t(cx, "servers-auto-join")))
                            .child(
                                div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "servers-auto-join-desc")),
                            ),
                    ),
            )
            .child(div().h(px(8.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .when(index.is_some() && !locked, |d| {
                        d.child(
                            button(
                                "server-remove",
                                ButtonKind::Ghost,
                                Some(IconName::Trash),
                                t(cx, "batch-remove"),
                                false,
                                cx,
                            )
                            .on_click(move |_, _, cx| {
                                let Some(i) = index else { return };
                                st_remove.update(cx, |s, cx| {
                                    s.editor = None;
                                    s.commit(
                                        &inst_remove,
                                        |l| {
                                            l.remove(i);
                                        },
                                        cx,
                                    )
                                });
                            }),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        button(
                            "server-save",
                            ButtonKind::Primary,
                            Some(IconName::Check),
                            t(cx, "action-save"),
                            false,
                            cx,
                        )
                        .when(can_save, |b| b.on_click(move |_, _, cx| save_server(&st_save, &inst_save, cx))),
                    ),
            )
            .into_any_element()
    }
}

fn save_server(st: &Entity<ServersState>, inst: &InstanceVm, cx: &mut App) {
    let Some((index, name, address, textures, auto)) = st.read(cx).editor.as_ref().map(|e| {
        (
            e.index,
            e.name.read(cx).value().trim().to_string(),
            e.address.read(cx).value().trim().to_string(),
            e.textures,
            e.auto_join,
        )
    }) else {
        return;
    };
    if address.is_empty() || svc::validate_address(&address).is_err() {
        return;
    }
    let name = if name.is_empty() { address.clone() } else { name };
    let addr2 = address.clone();
    st.update(cx, |s, cx| {
        s.editor = None;
        s.commit(
            inst,
            |l| match index.and_then(|i| l.servers.get_mut(i)) {
                Some(e) => {
                    e.set_name(&name);
                    e.set_ip(&address);
                    e.set_accept_textures(textures);
                }
                None => {
                    let mut e = ServerEntry::new(&name, &address);
                    e.set_accept_textures(textures);
                    l.add(e);
                }
            },
            cx,
        );
        s.refresh_status(cx);
    });
    // Auto-join lives in instance.toml (`launch.auto_join_server`).
    let current = inst.config.as_ref().and_then(|c| c.launch.auto_join_server.clone());
    let wanted = if auto {
        Some(addr2.clone())
    } else if current.as_deref() == Some(addr2.as_str()) {
        None
    } else {
        current.clone()
    };
    if wanted != current {
        let id = inst.id.clone();
        AppModels::get(cx).instances.update(cx, |l, cx| l.edit_config(&id, |c| c.launch.auto_join_server = wanted, cx));
    }
}
