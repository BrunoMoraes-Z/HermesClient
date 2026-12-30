//! Shell chrome: navigation rail, top bar, command palette, tasks popover and the new-instance modal.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient, px, rgb,
};

use crate::app::{GoBack, GoForward, HermesApp, Overlay, Route, SettingsSection, click};
use crate::i18n::{t, ta};
use crate::services::AppModels;
use crate::services::shortcuts::primary_display;
use crate::services::updates::UpdateStatus;
use crate::shortcuts::ShortcutAction;
use crate::theme::colors;
use crate::ui::widgets::{icon, keycap};
use crate::ui::window_controls::{DRAW_CAPTION_BUTTONS, MACOS_TRAFFIC_LIGHTS_INSET, TOPBAR_HEIGHT};

#[derive(Clone)]
enum PaletteAction {
    Go(Route),
    Theme(String),
    NewInstance,
    Play(String),
    AddMicrosoft,
    CreateOffline,
    SwitchAccount(String),
    NewGroup,
    RenameGroup(String),
    DeleteGroup(String),
    /// Server Hub: "Add server connection".
    AddServerConnection,
    /// Server Hub: "New local server" (wizard).
    NewLocalServer,
    /// Start / stop a local server (id).
    StartLocal(String),
    StopLocal(String),
}

struct PaletteItem {
    icon: IconName,
    label: SharedString,
    hint: SharedString,
    action: PaletteAction,
}

impl HermesApp {
    pub fn render_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let current = &self.history.current;
        let nav = |id: &'static str,
                   glyph: IconName,
                   active: bool,
                   route: Route,
                   tip: SharedString,
                   cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(44.))
                .rounded(px(10.))
                .cursor_pointer()
                .when(active, |d| d.bg(c.accent_soft))
                .when(!active, |d| d.hover(move |s| s.bg(c.surface2)))
                .child(icon(glyph, 20., if active { c.accent } else { c.muted }))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                .on_click(click(cx, move |this, _, cx| this.navigate(route.clone(), cx)))
        };
        let lib_active = matches!(current, Route::Library | Route::Instance { .. });
        let settings_active = matches!(current, Route::Settings(_));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .w(px(68.))
            .h_full()
            .pt(px(14. + MACOS_TRAFFIC_LIGHTS_INSET))
            .pb(px(14.))
            .gap(px(8.))
            .bg(c.rail)
            .border_r_1()
            .border_color(c.border)
            .child(
                // App mark: "H" with the brand gradient (#6AA2FF → #2F5FCB, design system §7).
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(40.))
                    .mb(px(14.))
                    .rounded(px(10.))
                    .bg(linear_gradient(
                        135.,
                        linear_color_stop(rgb(0x6AA2FF), 0.),
                        linear_color_stop(rgb(0x2F5FCB), 1.),
                    ))
                    .text_color(gpui_kit::white())
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child("H"),
            )
            .child(nav("nav-library", IconName::LibraryBig, lib_active, Route::Library, t(cx, "nav-library"), cx))
            // Server Hub (opt-in): between Library and Discover, with a badge when a connection fails.
            .when(crate::services::server_hub::enabled(cx), |d| {
                let failing =
                    crate::services::server_hub::HubModel::existing(cx).map(|h| h.read(cx).failing()).unwrap_or(0);
                let mut tip =
                    crate::services::shortcuts::tooltip(&t(cx, "hub-title"), ShortcutAction::OpenServerHub, cx);
                if failing > 0 {
                    tip.push_str(" · ");
                    tip.push_str(&ta(cx, "hub-rail-problems", crate::args![("count", failing as i64)]));
                }
                let active = matches!(current, Route::ServerHub(_));
                let route = Route::ServerHub(crate::ui::server_hub::HubRoute::Home);
                d.child(nav("nav-server-hub", IconName::ServerCog, active, route, tip.into(), cx).relative().when(
                    failing > 0,
                    |n| {
                        n.child(
                            div()
                                .absolute()
                                .top(px(7.))
                                .right(px(7.))
                                .size(px(8.))
                                .rounded(px(4.))
                                .bg(c.danger)
                                .border_1()
                                .border_color(c.rail),
                        )
                    },
                ))
            })
            // Share world (opt-in): after the Server Hub, with a dot while a tunnel is open.
            .when(crate::services::share_world::enabled(cx), |d| {
                let live = crate::services::share_world::tray_state(cx).is_some();
                let tip =
                    crate::services::shortcuts::tooltip(&t(cx, "share-title"), ShortcutAction::OpenShareWorld, cx);
                let active = matches!(current, Route::ShareWorld);
                d.child(
                    nav("nav-share-world", IconName::RadioTower, active, Route::ShareWorld, tip.into(), cx)
                        .relative()
                        .when(live, |n| {
                            n.child(
                                div()
                                    .absolute()
                                    .top(px(7.))
                                    .right(px(7.))
                                    .size(px(8.))
                                    .rounded(px(4.))
                                    .bg(c.success)
                                    .border_1()
                                    .border_color(c.rail),
                            )
                        }),
                )
            })
            .child(nav(
                "nav-discover",
                IconName::Compass,
                matches!(current, Route::Discover),
                Route::Discover,
                t(cx, "nav-discover"),
                cx,
            ))
            .child(nav(
                "nav-skins",
                IconName::Shirt,
                matches!(current, Route::Accounts),
                Route::Accounts,
                t(cx, "nav-skins"),
                cx,
            ))
            .child(div().flex_1())
            .child(nav(
                "nav-settings",
                IconName::Settings,
                settings_active,
                Route::Settings(SettingsSection::Appearance),
                t(cx, "nav-settings"),
                cx,
            ))
            .child(
                // Account avatar: the active account's skin head (face + hat layer).
                div()
                    .id("nav-account")
                    .size(px(32.))
                    .mt(px(6.))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .child(crate::ui::skin_view::active_account_head(32., cx))
                    // Account switcher (left or right click), next to the rail.
                    .on_mouse_down(
                        gpui_kit::MouseButton::Left,
                        cx.listener(|this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                            this.open_account_switcher(gpui_kit::point(px(76.), ev.position.y), cx)
                        }),
                    )
                    .on_mouse_down(
                        gpui_kit::MouseButton::Right,
                        cx.listener(|this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                            this.open_account_switcher(gpui_kit::point(px(76.), ev.position.y), cx)
                        }),
                    ),
            )
            .child(self.render_rail_version(cx))
            .into_any_element()
    }

    /// Launcher version under the account avatar; opens Settings → About & updates. When an update
    /// is available or ready to install it becomes an accent badge with a star.
    fn render_rail_version(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let version = crate::services::updates::CURRENT_VERSION;
        let update = match &crate::services::updates::model(cx).read(cx).status {
            UpdateStatus::Available(info) | UpdateStatus::Downloading { info, .. } => Some(info.version.to_string()),
            UpdateStatus::Ready(staged) => Some(staged.version.clone()),
            _ => None,
        };
        let tip = match &update {
            Some(v) => ta(cx, "rail-update-available", crate::args![("version", v.clone())]),
            None => ta(cx, "rail-version-tip", crate::args![("version", version)]),
        };
        let has_update = update.is_some();
        let color = if has_update { c.accent } else { c.subtle };
        div()
            .id("nav-version")
            .flex()
            .items_center()
            .justify_center()
            .gap(px(3.))
            .max_w(px(64.))
            .when(has_update, |d| {
                d.flex_col()
                    .mt(px(4.))
                    .py(px(3.))
                    .bg(c.accent_soft)
                    .border_1()
                    .border_color(c.accent)
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            })
            .px(px(4.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |s| s.bg(c.surface2))
            .text_size(px(10.))
            .text_color(color)
            .when(has_update, |d| d.child(crate::ui::widgets::icon(IconName::Star, 14., c.accent)))
            .child(div().truncate().child(ta(cx, "rail-version", crate::args![("version", version)])))
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            .on_click(click(cx, |this, _, cx| this.navigate(Route::Settings(SettingsSection::About), cx)))
            .into_any_element()
    }

    /// Labels of the breadcrumb and where each one leads.
    fn breadcrumb(&self, cx: &mut Context<Self>) -> Vec<(SharedString, Route)> {
        if let Route::ServerHub(r) = self.history.page() {
            return crate::ui::server_hub::breadcrumb(&r, cx);
        }
        let labels = match self.history.page() {
            Route::Library | Route::NewInstance | Route::IconPicker { .. } => vec![t(cx, "nav-library")],
            Route::Instance { id, .. } => {
                let name = AppModels::get(cx).instances.read(cx).get(&id).map(|i| i.name.clone()).unwrap_or_default();
                vec![t(cx, "nav-library"), name.into()]
            }
            Route::Discover => vec![t(cx, "nav-discover")],
            Route::Accounts => vec![t(cx, "breadcrumb-accounts")],
            Route::Settings(_) => vec![t(cx, "nav-settings")],
            Route::ShareWorld => vec![t(cx, "share-title")],
            Route::ServerHub(_) => Vec::new(),
        };
        labels.into_iter().map(|l| (l, Route::Library)).collect()
    }

    pub fn render_topbar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let caption = self.render_caption_buttons(window, cx);
        let crumbs = self.breadcrumb(cx);
        let last = crumbs.len().saturating_sub(1);
        let can_back = self.history.can_back();
        let can_fwd = self.history.can_forward();
        let hist_btn = |id: &'static str, glyph: IconName, enabled: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.))
                .rounded(px(6.))
                .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(c.surface2)))
                .child(icon(glyph, 16., if enabled { c.muted } else { c.subtle }))
        };
        let running = {
            let s = AppModels::get(cx).sessions.read(cx);
            s.sessions.first().map(|f| {
                (f.instance_id.clone(), f.instance_name.clone(), f.started_label.clone(), s.sessions.len() - 1)
            })
        };
        let jobs_active = AppModels::get(cx).jobs.read(cx).active_count() > 0;
        self.drag_region(div().id("topbar"), cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(TOPBAR_HEIGHT))
            .pl(px(20.))
            .pr(px(if DRAW_CAPTION_BUTTONS { 0. } else { 20. }))
            .border_b_1()
            .border_color(c.border)
            .child(
                hist_btn("nav-back", IconName::ChevronLeft, can_back)
                    .occlude()
                    .tooltip({
                        let tip = shortcut_tip("settings-shortcut-back", ShortcutAction::GoBack, cx);
                        move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.go_back(&GoBack, w, cx))),
            )
            .child(
                hist_btn("nav-forward", IconName::ChevronRight, can_fwd)
                    .occlude()
                    .tooltip({
                        let tip = shortcut_tip("settings-shortcut-forward", ShortcutAction::GoForward, cx);
                        move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.go_forward(&GoForward, w, cx))),
            )
            .child(div().flex().items_center().gap(px(8.)).ml(px(6.)).min_w_0().overflow_hidden().children(
                crumbs.into_iter().enumerate().flat_map(|(i, (crumb, target))| {
                    let mut parts = Vec::new();
                    if i > 0 {
                        parts.push(div().text_color(c.subtle).child("/").into_any_element());
                    }
                    let el = div()
                        .id(("crumb", i))
                        .min_w_0()
                        .truncate()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.text)
                        .when(i < last, |d| {
                            d.occlude()
                                .cursor_pointer()
                                .hover(move |s| s.text_color(c.accent))
                                .on_click(click(cx, move |this, _, cx| this.navigate(target.clone(), cx)))
                        })
                        .child(crumb);
                    parts.push(el.into_any_element());
                    parts
                }),
            ))
            .child(div().flex_1())
            .child(
                div()
                    .id("search-box")
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .w(px(300.))
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border)
                    .cursor_pointer()
                    .hover(move |s| s.border_color(c.border_strong))
                    .child(icon(IconName::Search, 15., c.muted))
                    .child(div().flex_1().truncate().text_color(c.muted).child(t(cx, "topbar-search")))
                    .when_some(primary_display(ShortcutAction::CommandPalette, cx), |d, k| d.child(keycap(k, &c)))
                    .on_click(cx.listener(|this, _, w, cx| this.open_palette_from_click(w, cx))),
            )
            .when_some(running, |d, (run_id, run_name, run_at, more)| {
                let label = if more > 0 {
                    format!("{run_name} · {run_at} (+{more})")
                } else {
                    format!("{run_name} · {run_at}")
                };
                let id = run_id.clone();
                d.child(
                    div()
                        .id("running-pill")
                        .occlude()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(34.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .bg(c.success_soft)
                        .cursor_pointer()
                        .child(div().size(px(7.)).rounded(px(4.)).bg(c.success))
                        .child(div().max_w(px(220.)).truncate().font_weight(FontWeight::MEDIUM).child(label))
                        .on_click(click(cx, move |this, _, cx| {
                            // Bedrock has no game log here: its page opens on Home.
                            let bedrock =
                                AppModels::get(cx).instances.read(cx).get(&id).is_some_and(|i| i.bedrock.is_some());
                            let tab =
                                if bedrock { crate::app::InstanceTab::Content } else { crate::app::InstanceTab::Logs };
                            this.navigate(Route::Instance { id: id.clone(), tab }, cx)
                        }))
                        .child(
                            div()
                                .id("running-stop")
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(22.))
                                .rounded(px(5.))
                                .hover(move |s| s.bg(c.danger_soft))
                                .tooltip({
                                    let tip = t(cx, "action-stop");
                                    move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                })
                                .child(div().size(px(10.)).rounded(px(2.)).border_1().border_color(c.danger))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    AppModels::get(cx).sessions.update(cx, |s, cx| s.stop(&run_id, cx));
                                })),
                        ),
                )
            })
            .child(
                div()
                    .id("tasks-button")
                    .occlude()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c.border)
                    .bg(if self.overlay == Overlay::Tasks { c.surface3 } else { c.surface })
                    .cursor_pointer()
                    .hover(move |s| s.bg(c.surface2))
                    .child(icon(IconName::Download, 16., c.muted))
                    .when(jobs_active, |d| {
                        d.child(div().absolute().top(px(5.)).right(px(5.)).size(px(7.)).rounded(px(4.)).bg(c.accent))
                    })
                    .tooltip({
                        let tip = t(cx, "tasks-title");
                        move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    })
                    .on_click(click(cx, |this, _, cx| {
                        this.overlay = if this.overlay == Overlay::Tasks { Overlay::None } else { Overlay::Tasks };
                        cx.notify();
                    })),
            )
            .when_some(caption, |d, b| d.child(b))
            .into_any_element()
    }

    fn open_palette_from_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Overlay::Palette;
        self.palette_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    fn palette_items(&self, cx: &mut Context<Self>) -> Vec<PaletteItem> {
        let query = self.palette_input.read(cx).value().to_lowercase();
        let mut items = vec![
            PaletteItem {
                icon: IconName::Plus,
                label: t(cx, "palette-new-instance"),
                hint: primary_display(ShortcutAction::NewInstance, cx)
                    .map(SharedString::from)
                    .unwrap_or_else(|| t(cx, "palette-kind-action")),
                action: PaletteAction::NewInstance,
            },
            PaletteItem {
                icon: IconName::LibraryBig,
                label: t(cx, "nav-library"),
                hint: t(cx, "palette-kind-screen"),
                action: PaletteAction::Go(Route::Library),
            },
            PaletteItem {
                icon: IconName::Compass,
                label: t(cx, "nav-discover"),
                hint: t(cx, "palette-kind-screen"),
                action: PaletteAction::Go(Route::Discover),
            },
            PaletteItem {
                icon: IconName::Shirt,
                label: t(cx, "nav-skins"),
                hint: t(cx, "palette-kind-screen"),
                action: PaletteAction::Go(Route::Accounts),
            },
            PaletteItem {
                icon: IconName::Settings,
                label: t(cx, "nav-settings"),
                hint: primary_display(ShortcutAction::OpenSettings, cx)
                    .map(SharedString::from)
                    .unwrap_or_else(|| t(cx, "palette-kind-screen")),
                action: PaletteAction::Go(Route::Settings(SettingsSection::Appearance)),
            },
        ];
        if crate::services::share_world::enabled(cx) {
            items.push(PaletteItem {
                icon: IconName::RadioTower,
                label: t(cx, "share-palette-open"),
                hint: primary_display(ShortcutAction::OpenShareWorld, cx)
                    .map(SharedString::from)
                    .unwrap_or_else(|| t(cx, "palette-kind-screen")),
                action: PaletteAction::Go(Route::ShareWorld),
            });
        }
        // Server Hub (only with the feature on): open, add a connection, connect to each saved one.
        if crate::ui::server_hub::available(cx) {
            items.push(PaletteItem {
                icon: IconName::ServerCog,
                label: t(cx, "hub-palette-open"),
                hint: primary_display(ShortcutAction::OpenServerHub, cx)
                    .map(SharedString::from)
                    .unwrap_or_else(|| t(cx, "palette-kind-screen")),
                action: PaletteAction::Go(Route::ServerHub(crate::ui::server_hub::HubRoute::Home)),
            });
            items.push(PaletteItem {
                icon: IconName::Plus,
                label: t(cx, "hub-palette-add"),
                hint: t(cx, "palette-kind-action"),
                action: PaletteAction::AddServerConnection,
            });
            // Local servers: new, start/stop and open each one.
            items.push(PaletteItem {
                icon: IconName::HardDriveDownload,
                label: t(cx, "local-palette-new"),
                hint: t(cx, "palette-kind-action"),
                action: PaletteAction::NewLocalServer,
            });
            {
                let local = crate::services::server_hub::local::LocalServers::get(cx);
                local.update(cx, |m, cx| m.ensure_loaded(cx));
                let servers: Vec<(String, String, bool)> = {
                    let m = local.read(cx);
                    m.servers
                        .iter()
                        .map(|s| (s.config.id.to_string(), s.config.name.clone(), m.state(&s.config.id).is_alive()))
                        .collect()
                };
                for (id, name, alive) in servers {
                    items.push(PaletteItem {
                        icon: if alive { IconName::Square } else { IconName::Play },
                        label: ta(
                            cx,
                            if alive { "local-palette-stop" } else { "local-palette-start" },
                            crate::args![("name", name.clone())],
                        ),
                        hint: t(cx, "palette-kind-action"),
                        action: if alive {
                            PaletteAction::StopLocal(id.clone())
                        } else {
                            PaletteAction::StartLocal(id.clone())
                        },
                    });
                    items.push(PaletteItem {
                        icon: IconName::HardDrive,
                        label: ta(cx, "local-palette-open", crate::args![("name", name)]),
                        hint: t(cx, "palette-kind-screen"),
                        action: PaletteAction::Go(crate::ui::server_hub::local::route(
                            &id,
                            crate::ui::server_hub::local::LocalTab::Console,
                        )),
                    });
                }
            }
            if let Some(hub) = crate::services::server_hub::HubModel::existing(cx) {
                let hub = hub.read(cx);
                for conn in &hub.connections {
                    match &conn.target {
                        hermes_servers::ConnectionTarget::Rcon { .. } => items.push(PaletteItem {
                            icon: IconName::SquareTerminal,
                            label: ta(cx, "hub-palette-connect", crate::args![("name", conn.name.clone())]),
                            hint: t(cx, "palette-kind-action"),
                            action: PaletteAction::Go(Route::ServerHub(crate::ui::server_hub::HubRoute::Rcon(conn.id))),
                        }),
                        hermes_servers::ConnectionTarget::Panel { .. } => {
                            for s in hub.panels.get(&conn.id).map(|p| p.servers.as_slice()).unwrap_or_default() {
                                items.push(PaletteItem {
                                    icon: IconName::Server,
                                    label: ta(
                                        cx,
                                        "hub-palette-connect",
                                        crate::args![("name", hub.server_name(conn.id, &s.server))],
                                    ),
                                    hint: SharedString::from(conn.name.clone()),
                                    action: PaletteAction::Go(Route::ServerHub(
                                        crate::ui::server_hub::HubRoute::Panel {
                                            conn: conn.id,
                                            server: s.server.identifier.clone(),
                                            tab: crate::ui::server_hub::PanelTab::Console,
                                        },
                                    )),
                                });
                            }
                        }
                    }
                }
            }
        }
        let instances = AppModels::get(cx).instances.read(cx).instances.clone();
        for i in &instances {
            items.push(PaletteItem {
                icon: IconName::Play,
                label: ta(cx, "palette-play-instance", crate::args![("name", i.name.clone())]),
                hint: t(cx, "palette-kind-action"),
                action: PaletteAction::Play(i.id.clone()),
            });
        }
        for i in &instances {
            items.push(PaletteItem {
                icon: i.art.glyph,
                label: ta(cx, "palette-open-instance", crate::args![("name", i.name.clone())]),
                hint: t(cx, "palette-kind-instance"),
                action: PaletteAction::Go(Route::Instance { id: i.id.clone(), tab: crate::app::InstanceTab::Content }),
            });
        }
        // Library groups: create, rename, delete.
        items.push(PaletteItem {
            icon: IconName::FolderPlus,
            label: t(cx, "library-new-group"),
            hint: t(cx, "palette-kind-action"),
            action: PaletteAction::NewGroup,
        });
        let groups = AppModels::get(cx).instances.read(cx).groups.clone();
        for g in groups.iter().filter(|g| !g.id.is_empty()) {
            items.push(PaletteItem {
                icon: IconName::FolderPen,
                label: ta(cx, "palette-rename-group", crate::args![("name", g.name.clone())]),
                hint: t(cx, "palette-kind-action"),
                action: PaletteAction::RenameGroup(g.id.clone()),
            });
        }
        for g in groups.iter().filter(|g| !g.id.is_empty()) {
            items.push(PaletteItem {
                icon: IconName::Trash,
                label: ta(cx, "palette-delete-group", crate::args![("name", g.name.clone())]),
                hint: t(cx, "palette-kind-action"),
                action: PaletteAction::DeleteGroup(g.id.clone()),
            });
        }
        // Accounts: add, create an offline profile, switch, manage.
        let (accounts, default, ms_available) = {
            let s = AppModels::get(cx).accounts.read(cx);
            (
                crate::ui::account_switcher::switcher_entries(&s.accounts, s.default.as_deref()),
                s.default.clone(),
                s.microsoft_available,
            )
        };
        if ms_available {
            items.push(PaletteItem {
                icon: IconName::UserPlus,
                label: t(cx, "switcher-add-microsoft"),
                hint: t(cx, "palette-kind-action"),
                action: PaletteAction::AddMicrosoft,
            });
        }
        items.push(PaletteItem {
            icon: IconName::UserRoundPlus,
            label: t(cx, "switcher-create-offline"),
            hint: t(cx, "palette-kind-action"),
            action: PaletteAction::CreateOffline,
        });
        for a in accounts {
            let active = default.as_deref() == Some(a.id.as_str());
            items.push(PaletteItem {
                icon: if a.kind == hermes_core::AccountKind::Microsoft {
                    IconName::UserRound
                } else {
                    IconName::WifiOff
                },
                label: ta(cx, "palette-switch-account", crate::args![("name", a.name.clone())]),
                hint: if active { t(cx, "palette-kind-active") } else { t(cx, "palette-kind-account") },
                action: PaletteAction::SwitchAccount(a.id),
            });
        }
        items.push(PaletteItem {
            icon: IconName::UserCog,
            label: t(cx, "palette-manage-accounts"),
            hint: t(cx, "palette-kind-screen"),
            action: PaletteAction::Go(Route::Accounts),
        });
        let theme_ids: Vec<String> =
            cx.global::<crate::settings::AppSettings>().themes.all().map(|t| t.id.clone()).collect();
        for id in theme_ids {
            let name = crate::ui::settings_view::theme_display_name(&id, cx);
            items.push(PaletteItem {
                icon: IconName::Palette,
                label: ta(cx, "palette-change-theme", crate::args![("name", name.to_string())]),
                hint: t(cx, "palette-kind-action"),
                action: PaletteAction::Theme(id),
            });
        }
        if !query.is_empty() {
            items.retain(|it| it.label.to_lowercase().contains(&query));
        }
        items
    }

    fn run_palette_action(&mut self, action: PaletteAction, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(window, cx);
        match action {
            PaletteAction::Go(r) => self.navigate(r, cx),
            PaletteAction::Theme(id) => crate::settings::set_theme(&id, cx),
            PaletteAction::NewInstance => self.navigate(Route::NewInstance, cx),
            PaletteAction::Play(id) => AppModels::get(cx)
                .sessions
                .update(cx, |s, cx| s.play(&id, crate::services::launch::LaunchOptions::default(), cx)),
            PaletteAction::AddMicrosoft => self.add_microsoft_account(window, cx),
            PaletteAction::CreateOffline => self.create_offline_profile(window, cx),
            PaletteAction::SwitchAccount(id) => self.switch_account(&id, cx),
            PaletteAction::NewGroup => self.start_new_group(window, cx),
            PaletteAction::RenameGroup(id) => {
                self.navigate(Route::Library, cx);
                let settings = cx.global_mut::<crate::settings::AppSettings>();
                if settings.config.library.group_by != hermes_store::LibraryGroupBy::Group {
                    settings.config.library.group_by = hermes_store::LibraryGroupBy::Group;
                    crate::settings::AppSettings::save(cx);
                }
                self.start_group_rename(&id, window, cx);
            }
            PaletteAction::DeleteGroup(id) => self.request_delete_group(&id, cx),
            PaletteAction::AddServerConnection => {
                self.navigate(Route::ServerHub(crate::ui::server_hub::HubRoute::Home), cx);
                crate::ui::server_hub::open_add_dialog(self, false, window, cx);
            }
            PaletteAction::NewLocalServer => {
                self.navigate(Route::ServerHub(crate::ui::server_hub::HubRoute::Home), cx);
                crate::ui::server_hub::local::open_wizard(self, window, cx);
            }
            PaletteAction::StartLocal(id) => {
                if let Some(id) = hermes_core::InstanceId::parse(&id) {
                    let m = crate::services::server_hub::local::LocalServers::get(cx);
                    m.update(cx, |m, cx| m.start(&id, cx));
                }
            }
            PaletteAction::StopLocal(id) => {
                if let Some(id) = hermes_core::InstanceId::parse(&id) {
                    let m = crate::services::server_hub::local::LocalServers::get(cx);
                    m.update(cx, |m, cx| m.stop(&id, cx));
                }
            }
        }
    }

    pub fn run_first_palette_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay != Overlay::Palette {
            return;
        }
        if let Some(first) = self.palette_items(cx).into_iter().next() {
            self.run_palette_action(first.action, window, cx);
        }
    }

    fn scrim(&self, id: &'static str, cx: &mut Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        let c = colors(cx);
        div()
            .id(id)
            .absolute()
            .inset_0()
            .bg(c.overlay)
            .occlude()
            .on_click(cx.listener(|this, _, w, cx| this.close_overlay(w, cx)))
    }

    pub fn render_palette(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let items = self.palette_items(cx);
        let count = items.len();
        let rows = items
            .into_iter()
            .take(9)
            .enumerate()
            .map(|(i, it)| {
                let action = it.action.clone();
                div()
                    .id(("palette-item", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(38.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(i == 0, |d| d.bg(c.accent_soft))
                    .hover(move |s| s.bg(c.surface2))
                    .child(icon(it.icon, 16., if i == 0 { c.accent } else { c.muted }))
                    .child(div().flex_1().truncate().child(it.label))
                    .child(div().text_size(px(12.)).text_color(c.subtle).child(it.hint))
                    .on_click(cx.listener(move |this, _, w, cx| this.run_palette_action(action.clone(), w, cx)))
            })
            .collect::<Vec<_>>();
        self.scrim("palette-scrim", cx)
            .flex()
            .justify_center()
            .items_start()
            .pt(px(90.))
            .child(
                div()
                    .id("palette")
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .w(px(580.))
                    .max_h(px(520.))
                    .rounded(px(14.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border_strong)
                    .overflow_hidden()
                    .child(
                        div()
                            .p(px(10.))
                            .border_b_1()
                            .border_color(c.border)
                            .child(Input::new(&self.palette_input).prefix(icon(IconName::Search, 16., c.muted))),
                    )
                    .child(div().flex().flex_col().p(px(6.)).children(rows).when(count == 0, |d| {
                        d.child(div().p(px(16.)).text_color(c.muted).child(t(cx, "palette-empty")))
                    }))
                    .child(
                        div()
                            .flex()
                            .gap(px(14.))
                            .px(px(14.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(c.border)
                            .text_size(px(12.))
                            .text_color(c.subtle)
                            .child(t(cx, "palette-footer")),
                    ),
            )
            .into_any_element()
    }
}

/// Tooltip `"<action> (<current primary chord>)"`.
fn shortcut_tip(label_id: &str, action: ShortcutAction, cx: &App) -> SharedString {
    crate::services::shortcuts::tooltip(&t(cx, label_id), action, cx).into()
}
