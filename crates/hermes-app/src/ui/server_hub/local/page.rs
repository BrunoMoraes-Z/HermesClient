//! A local server's page (frames 44, 55, 58–60): header with the editable icon, status, chips,
//! power buttons (Start / Restart / Stop / Force with confirmations), folder and "…" menu, the
//! tab strip, and the tab bodies.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use hermes_core::InstanceId;
use hermes_local_servers::ServerJava;

use super::{LocalDialog, LocalPower, LocalServerHandle, LocalTab};
use crate::app::{HermesApp, Route};
use crate::i18n::{I18n, t, ta};
use crate::services::server_hub::local::{LocalServers, LogEntry, RunState};
use crate::theme::colors;
use crate::ui::kit::activatable;
use crate::ui::menu::MenuEntry;
use crate::ui::server_hub::console::{ConsoleBuf, ConsoleHost, PanelLine};
use crate::ui::server_hub::{HubRoute, btn, btn_disabled};
use crate::ui::widgets::{ButtonKind, icon, keycap};

/// Choices of the "port in use" banner (frame 59).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortChoice {
    UseSuggested,
    StopOther,
    Custom,
}

/// UI state of the open server page (one at a time).
pub struct LocalPage {
    pub id: InstanceId,
    pub con: ConsoleBuf,
    /// Next runtime log row to copy into the console.
    cursor: u64,
    // Settings tab.
    pub name_input: Entity<InputState>,
    pub jvm_input: Entity<InputState>,
    pub java_path_input: Entity<InputState>,
    pub settings_scroll: ScrollHandle,
    pub settings_section: usize,
    /// Open dropdown of the settings tab (`java`, `on-close`, `isolation`).
    pub open_dropdown: Option<&'static str>,
    // Port in use (frame 59).
    pub port_choice: PortChoice,
    pub port_input: Entity<InputState>,
    pub remember_free_port: bool,
    // EULA (frame 60).
    pub eula_checked: bool,
    _subs: Vec<Subscription>,
}

impl ConsoleHost for LocalPage {
    fn con(&self) -> &ConsoleBuf {
        &self.con
    }

    fn con_mut(&mut self) -> &mut ConsoleBuf {
        &mut self.con
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.con.take_command(window, cx) else { return };
        let id = self.id.clone();
        LocalServers::get(cx).update(cx, |m, cx| m.send_command(&id, &text, cx));
        cx.notify();
    }
}

impl LocalPage {
    pub fn new(id: InstanceId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (con, mut subs) = ConsoleBuf::new("HERMES", window, cx);
        con.input.update(cx, |i, cx| {
            let ph = t(cx, "local-command-placeholder");
            i.set_placeholder(ph, window, cx)
        });
        let name_input = cx.new(|cx| InputState::new(window, cx));
        let jvm_input = cx.new(|cx| InputState::new(window, cx));
        let java_path_input = cx.new(|cx| InputState::new(window, cx));
        let port_input = cx.new(|cx| InputState::new(window, cx));
        let ph = t(cx, "local-port-placeholder");
        port_input.update(cx, |i, cx| i.set_placeholder(ph, window, cx));
        let m = LocalServers::get(cx);
        if let Some(vm) = m.read(cx).server(&id).cloned() {
            let name = vm.config.name.clone();
            let jvm = vm.config.java.extra_args.join(" ");
            let path = vm.config.java.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
            name_input.update(cx, |i, cx| i.set_value(name, window, cx));
            jvm_input.update(cx, |i, cx| i.set_value(jvm, window, cx));
            java_path_input.update(cx, |i, cx| i.set_value(path, window, cx));
        }
        let id2 = id.clone();
        subs.push(cx.subscribe(&name_input, move |this: &mut Self, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let name = input.read(cx).value().trim().to_owned();
                let _ = &id2;
                this.commit_name(name, cx);
            }
        }));
        subs.push(cx.subscribe(&jvm_input, |this: &mut Self, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Blur) {
                let args = crate::services::server_hub::local_logic::split_args(&input.read(cx).value());
                this.edit_java(cx, |j| j.extra_args = args);
            } else if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));
        subs.push(cx.subscribe(&java_path_input, |this: &mut Self, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let p = input.read(cx).value().trim().to_owned();
                this.edit_java(cx, |j| j.path = (!p.is_empty()).then(|| p.into()));
            }
        }));
        subs.push(cx.subscribe(&port_input, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));
        subs.push(cx.observe(&m, |_, _, cx| cx.notify()));
        Self {
            id,
            con,
            cursor: 0,
            name_input,
            jvm_input,
            java_path_input,
            settings_scroll: ScrollHandle::new(),
            settings_section: 0,
            open_dropdown: None,
            port_choice: PortChoice::UseSuggested,
            port_input,
            remember_free_port: false,
            eula_checked: false,
            _subs: subs,
        }
    }

    fn commit_name(&mut self, name: String, cx: &mut Context<Self>) {
        let id = self.id.clone();
        let m = LocalServers::get(cx);
        if m.read(cx).server(&id).is_some_and(|s| s.config.name == name) {
            return;
        }
        if let Err(e) = m.update(cx, |m, cx| m.rename(&id, &name, cx)) {
            crate::services::server_hub::local::toast_error(&e, cx);
        }
    }

    pub fn edit_java(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ServerJava)) {
        let id = self.id.clone();
        let m = LocalServers::get(cx);
        if let Err(e) = m.update(cx, |m, cx| m.update_config(&id, |c| f(&mut c.java), cx)) {
            crate::services::server_hub::local::toast_error(&e, cx);
        }
    }

    /// Copies new runtime log rows into the console (and the player names for Tab).
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let m = LocalServers::get(cx);
        let rows: Vec<_> = {
            let m = m.read(cx);
            let Some(rt) = m.runtime(&self.id) else { return };
            self.con.players = rt.players.clone();
            if rt.next_seq < self.cursor || rt.log.front().is_none_or(|r| r.seq > self.cursor && self.cursor > 0) {
                // The log was cleared (or trimmed past us): start over.
                if rt.next_seq < self.cursor || rt.log.is_empty() {
                    self.con.clear_lines();
                    self.cursor = rt.log.front().map(|r| r.seq).unwrap_or(rt.next_seq);
                }
            }
            rt.log.iter().filter(|r| r.seq >= self.cursor).cloned().collect()
        };
        if rows.is_empty() {
            return;
        }
        for row in rows {
            self.cursor = row.seq + 1;
            let mut line = match row.entry {
                LogEntry::Server(l) => {
                    self.con.push_parsed(l);
                    continue;
                }
                LogEntry::Hermes(m) => PanelLine::panel(cx.global::<I18n>().message(&m)),
                LogEntry::Command(c) => PanelLine::command(&c),
            };
            line.time = row.time;
            self.con.push_line(line);
        }
    }
}

/// The page entity of a server (replacing another server's page).
pub fn page(
    app: &mut HermesApp,
    id: &InstanceId,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> Entity<LocalPage> {
    let st = super::super::ui(app, window, cx);
    if let Some(p) = st.read(cx).local.page.clone()
        && p.read(cx).id == *id
    {
        return p;
    }
    let entity = cx.new(|cx| LocalPage::new(id.clone(), window, cx));
    let obs = cx.observe(&entity, |_, _, cx| cx.notify());
    st.update(cx, |s, cx| {
        s.local.page = Some(entity.clone());
        s.local.page_sub = Some(obs);
        cx.notify();
    });
    entity
}

/// Localized state label and colour (status next to the title, Hub rows).
pub fn state_label(m: &LocalServers, id: &InstanceId, cx: &App) -> (SharedString, gpui_kit::Hsla, IconName) {
    let c = colors(cx);
    let rt = m.runtime(id);
    match m.state(id) {
        RunState::Running => {
            let up = rt.and_then(|r| r.uptime()).map(|d| d.as_millis() as u64).unwrap_or(0);
            let label = if up > 0 {
                ta(cx, "local-state-online-for", crate::args![("time", super::super::uptime_label(up, cx).to_string())])
            } else {
                t(cx, "hub-state-online")
            };
            (label, c.success, IconName::Circle)
        }
        RunState::Starting => {
            let label = match rt.and_then(|r| r.progress) {
                Some(p) => ta(cx, "local-state-starting-pct", crate::args![("percent", i64::from(p))]),
                None => t(cx, "hub-state-starting"),
            };
            (label, c.warning, IconName::LoaderCircle)
        }
        RunState::Stopping => (t(cx, "hub-state-stopping"), c.warning, IconName::LoaderCircle),
        RunState::Installing => (t(cx, "local-state-installing"), c.accent, IconName::Download),
        RunState::Crashed => {
            let code = rt.and_then(|r| r.exit.as_ref()).map(|e| e.code).unwrap_or(1);
            (ta(cx, "local-state-crashed", crate::args![("code", code)]), c.danger, IconName::CircleX)
        }
        RunState::PortInUse => (t(cx, "local-state-port-in-use"), c.danger, IconName::CircleAlert),
        RunState::NeedsEula => (t(cx, "local-state-eula"), c.warning, IconName::ScrollText),
        RunState::Stopped => (t(cx, "local-state-stopped"), c.muted, IconName::CircleStop),
    }
}

/// `Paper 1.21.4 · build 232`, `Vanilla 25w03a (snapshot)`, `Forge 47.3.0 · MC 1.20.1`.
pub fn version_label(cfg: &hermes_local_servers::ServerConfig, cx: &App) -> String {
    let kind = cfg.kind.display_name();
    // Vanilla has no builds (the catalog's build id is just `release`).
    let build = cfg.build.as_ref().filter(|_| cfg.kind != hermes_local_servers::ServerKind::Vanilla);
    match (build, cfg.kind.mod_loader()) {
        (Some(b), Some(_)) if !b.is_empty() => format!("{kind} {b} · MC {}", cfg.game_version),
        (Some(b), None) if !b.is_empty() => ta(
            cx,
            "local-chip-build",
            crate::args![("kind", kind), ("game", cfg.game_version.clone()), ("build", b.clone())],
        )
        .to_string(),
        _ if !cfg.game_version.contains('.') => {
            ta(cx, "local-chip-snapshot", crate::args![("kind", kind), ("game", cfg.game_version.clone())]).to_string()
        }
        _ => format!("{kind} {}", cfg.game_version),
    }
}

/// `Java 21 (auto)` / `Java 17 (Hermes)` / `Java (custom)`.
pub fn java_label(cfg: &hermes_local_servers::ServerConfig, running_major: Option<u32>, cx: &App) -> SharedString {
    let major = running_major.or(cfg.java_major).map(|m| m.to_string()).unwrap_or_default();
    let mode = match cfg.java.mode {
        hermes_core::instance::JavaMode::Auto => "local-java-auto",
        hermes_core::instance::JavaMode::Managed => "local-java-managed",
        hermes_core::instance::JavaMode::Path => "local-java-custom",
    };
    ta(cx, "local-chip-java", crate::args![("major", major), ("mode", t(cx, mode).to_string())])
}

#[allow(clippy::too_many_arguments)]
fn power_button(
    id: &'static str,
    glyph: IconName,
    label: SharedString,
    kind: ButtonKind,
    enabled: bool,
    hint: Option<&'static str>,
    cx: &mut Context<HermesApp>,
    f: impl Fn(&mut HermesApp, &mut Window, &mut Context<HermesApp>) + 'static,
) -> AnyElement {
    let c = colors(cx);
    if !enabled {
        return btn_disabled(id, Some(glyph), label, cx).into_any_element();
    }
    if kind == ButtonKind::Danger {
        return super::super::rcon::danger_outline(id, glyph, label, cx, f);
    }
    btn(id, kind, Some(glyph), label, cx, f).when_some(hint, |d, h| d.child(keycap(h, &c))).into_any_element()
}

fn power(id: &InstanceId, p: LocalPower, app: &mut HermesApp, w: &mut Window, cx: &mut Context<HermesApp>) {
    let m = LocalServers::get(cx);
    let players = m.read(cx).runtime(id).map(|r| r.players.len()).unwrap_or(0);
    // Stopping or restarting an empty server needs no confirmation; Force always asks.
    if p == LocalPower::Kill || players > 0 {
        super::ask(app, LocalDialog::Power(id.to_string(), p), w, cx);
        return;
    }
    run_power(id, p, cx);
}

pub fn run_power(id: &InstanceId, p: LocalPower, cx: &mut App) {
    let m = LocalServers::get(cx);
    m.update(cx, |m, cx| match p {
        LocalPower::Stop => m.stop(id, cx),
        LocalPower::Restart => m.restart(id, cx),
        LocalPower::Kill => m.kill(id, cx),
    });
}

/// Starts (Ctrl+Enter on the page).
pub fn start(id: &InstanceId, cx: &mut App) {
    LocalServers::get(cx).update(cx, |m, cx| m.start(id, cx));
}

pub fn render(
    app: &mut HermesApp,
    id: &str,
    tab: LocalTab,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let model = LocalServers::get(cx);
    model.update(cx, |m, cx| m.ensure_loaded(cx));
    let Some(sid) = InstanceId::parse(id) else { return div().into_any_element() };
    let Some(vm) = model.read(cx).server(&sid).cloned() else {
        let loaded = model.read(cx).loaded;
        return div()
            .flex()
            .flex_1()
            .justify_center()
            .pt(px(80.))
            .text_color(c.muted)
            .child(if loaded { t(cx, "local-not-found") } else { SharedString::default() })
            .into_any_element();
    };
    let handle = LocalServerHandle { id: sid.clone(), model: model.clone() };
    let p = page(app, &sid, window, cx);
    p.update(cx, |p, cx| p.sync(cx));
    let state = model.read(cx).state(&sid);
    let (label, color, glyph) = state_label(model.read(cx), &sid, cx);
    let content = vm.config.kind.content();

    // Title status.
    let status = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(color)
        .child(match state {
            RunState::Running => super::super::dot(color).into_any_element(),
            RunState::Starting | RunState::Stopping => crate::ui::widgets::spinner(13., color),
            _ => icon(glyph, 14., color).into_any_element(),
        })
        .child(label)
        .into_any_element();

    // Chips.
    let running_major = model.read(cx).runtime(&sid).and_then(|r| r.java_major);
    let mut chips: Vec<AnyElement> = vec![
        super::super::meta_chip(
            Some(IconName::Monitor),
            if vm.prefs.imported { t(cx, "local-chip-imported") } else { t(cx, "local-chip-local") },
            c.muted,
            &c,
        )
        .into_any_element(),
        super::super::meta_chip(Some(IconName::Box), version_label(&vm.config, cx), c.muted, &c).into_any_element(),
    ];
    if vm.config.kind.is_experimental() {
        chips.push(
            super::super::meta_chip(Some(IconName::FlaskConical), t(cx, "local-badge-experimental"), c.warning, &c)
                .into_any_element(),
        );
    }
    chips.push(
        super::super::meta_chip(Some(IconName::Coffee), java_label(&vm.config, running_major, cx), c.muted, &c)
            .into_any_element(),
    );
    let address = format!("localhost:{}", vm.config.port);
    let copy = address.clone();
    chips.push(
        super::super::meta_chip(None, address, c.text, &c)
            .child(div().id("local-copy-address").cursor_pointer().child(icon(IconName::Copy, 12., c.muted)).on_click(
                move |_, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                },
            ))
            .into_any_element(),
    );

    // Power buttons.
    let alive = state.is_alive();
    let can_start = matches!(state, RunState::Stopped | RunState::Crashed | RunState::PortInUse | RunState::NeedsEula);
    let crashed = state == RunState::Crashed;
    let (i1, i2, i3, i4) = (sid.clone(), sid.clone(), sid.clone(), sid.clone());
    let mut actions = div().flex().flex_none().items_center().gap(px(8.));
    if crashed {
        actions = actions.child(power_button(
            "local-power-restart",
            IconName::RotateCcw,
            t(cx, "hub-power-restart"),
            ButtonKind::Primary,
            true,
            Some("Ctrl Enter"),
            cx,
            move |_, _, cx| start(&i2, cx),
        ));
    } else {
        actions = actions
            .child(power_button(
                "local-power-start",
                IconName::Play,
                t(cx, "hub-power-start"),
                ButtonKind::Secondary,
                can_start,
                can_start.then_some("Ctrl Enter"),
                cx,
                move |_, _, cx| start(&i1, cx),
            ))
            .child(power_button(
                "local-power-restart",
                IconName::RotateCcw,
                t(cx, "hub-power-restart"),
                ButtonKind::Secondary,
                state == RunState::Running,
                None,
                cx,
                move |this, w, cx| power(&i2, LocalPower::Restart, this, w, cx),
            ));
    }
    actions = actions
        .child(power_button(
            "local-power-stop",
            IconName::Square,
            t(cx, "hub-power-stop"),
            ButtonKind::Secondary,
            matches!(state, RunState::Running | RunState::Starting),
            None,
            cx,
            move |this, w, cx| power(&i3, LocalPower::Stop, this, w, cx),
        ))
        .child(power_button(
            "local-power-kill",
            IconName::Zap,
            t(cx, "local-power-kill"),
            ButtonKind::Danger,
            alive,
            None,
            cx,
            move |this, w, cx| power(&i4, LocalPower::Kill, this, w, cx),
        ));
    let dir = vm.dir.clone();
    actions = actions
        .child(super::super::icon_btn(
            "local-open-folder",
            IconName::FolderOpen,
            t(cx, "local-open-folder"),
            cx,
            move |_, _, cx| {
                if !LocalServers::get(cx).read(cx).mock {
                    cx.open_with_system(&dir);
                }
            },
        ))
        .child(more_button(&vm, cx));

    // Editable icon (hover: pencil, tooltip "Change icon · server-icon.png").
    let icon_id = id.to_owned();
    let tip = t(cx, "local-change-icon-tip");
    let tile = div().child(
        div()
            .id("local-header-icon")
            .relative()
            .size(px(48.))
            .rounded(px(10.))
            .cursor_pointer()
            .child(super::icon::server_tile(&vm, 48., cx))
            .child(
                div()
                    .id("local-header-icon-edit")
                    .absolute()
                    .inset_0()
                    .rounded(px(10.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.)
                    .bg(c.overlay)
                    .hover(|s| s.opacity(1.))
                    .child(icon(IconName::Pencil, 18., gpui_kit::white())),
            )
            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
            .on_click(cx.listener(move |this, _, w, cx| {
                super::open_icon_picker(this, super::IconTarget::Server(icon_id.clone()), w, cx)
            })),
    );
    let header =
        super::super::page_header(tile, vm.config.name.clone().into(), status, chips, actions.into_any_element(), &c);

    // Tabs.
    let tabs = div()
        .id("local-tabs")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .px(px(28.))
        .border_b_1()
        .border_color(c.border)
        .overflow_x_scroll()
        .children(LocalTab::ALL.into_iter().filter(|t| t.available(content)).map(|tb| {
            let active = tb == tab;
            let badge = super::tab_count(&handle, tb, cx);
            let route = super::route(id, tb);
            activatable(
                div()
                    .id(gpui_kit::ElementId::Name(format!("local-tab-{}", tb.slug()).into()))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(7.))
                    .h(px(40.))
                    .px(px(10.))
                    .border_b_2()
                    .border_color(if active { c.accent } else { gpui_kit::transparent_black() })
                    .text_color(if active { c.text } else { c.muted })
                    .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(c.text))
                    .child(icon(tb.icon(content), 14., if active { c.accent } else { c.muted }))
                    .child(t(cx, tb.label_id(content)))
                    .when_some(badge, |d, b| {
                        d.child(
                            div()
                                .px(px(6.))
                                .h(px(18.))
                                .flex()
                                .items_center()
                                .rounded(px(9.))
                                .bg(c.surface3)
                                .text_size(px(11.))
                                .text_color(c.muted)
                                .child(b.to_string()),
                        )
                    }),
                cx,
                move |this, _, cx| {
                    // Unsaved Properties edits ask first (`guard_navigation`).
                    if !crate::ui::server_hub::guard_navigation(
                        this,
                        crate::ui::server_hub::Pending::Navigate(route.clone()),
                        cx,
                    ) {
                        this.replace_route(route.clone(), cx)
                    }
                },
            )
        }));

    let body: AnyElement = match tab {
        LocalTab::Console => super::console::render(app, &p, &handle, window, cx),
        LocalTab::Settings => super::settings::render(app, &p, &handle, window, cx),
        LocalTab::Properties => {
            let body = super::render_properties(app, &handle, window, cx);
            match super::render_motd(app, &handle, window, cx) {
                Some(motd) => {
                    div().relative().flex().flex_col().flex_1().min_h_0().child(body).child(motd).into_any_element()
                }
                None => body,
            }
        }
        LocalTab::Worlds => super::render_worlds(app, &handle, window, cx),
        LocalTab::Content => super::render_plugins(app, &handle, window, cx),
        LocalTab::Files => super::render_files(app, &handle, window, cx),
    };
    let start_id = sid.clone();
    div()
        .id("local-page")
        .flex()
        .flex_col()
        .size_full()
        .on_key_down(move |ev: &gpui_kit::KeyDownEvent, _, cx| {
            let ks = &ev.keystroke;
            if ks.key == "enter" && ks.modifiers.secondary(cx) {
                cx.stop_propagation();
                start(&start_id, cx);
            }
        })
        .child(header)
        .child(tabs)
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
        .into_any_element()
}

/// "…": export `.mrpack`, create an instance to play, duplicate, delete.
fn more_button(vm: &crate::services::server_hub::local::LocalServerVm, cx: &mut Context<HermesApp>) -> AnyElement {
    let id = vm.config.id.to_string();
    let modded = vm.config.kind.mod_loader().is_some();
    let el = crate::ui::widgets::icon_button("local-more", IconName::Ellipsis, 34., true, cx);
    el.on_mouse_down(
        gpui_kit::MouseButton::Left,
        cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
            cx.stop_propagation();
            let (a, b, d, s) = (id.clone(), id.clone(), id.clone(), id.clone());
            let mut entries = vec![
                MenuEntry::item(IconName::Gamepad2, t(cx, "local-menu-create-instance"), move |_, _, cx| {
                    super::settings::create_instance(&a, cx)
                }),
                MenuEntry::item(IconName::PackageOpen, t(cx, "local-menu-export-mrpack"), move |_, _, cx| {
                    super::settings::export_mrpack(&b, cx)
                })
                .disabled(!modded),
                MenuEntry::item(IconName::FileArchive, t(cx, "local-menu-export-zip"), move |_, _, cx| {
                    super::settings::export_zip(&s, cx)
                }),
                MenuEntry::Separator,
            ];
            let settings = super::route(&id, LocalTab::Settings);
            entries.push(MenuEntry::item(IconName::Settings, t(cx, "hub-tab-settings"), move |this, _, cx| {
                this.replace_route(settings.clone(), cx)
            }));
            entries.push(
                MenuEntry::item(IconName::Trash, t(cx, "local-delete"), move |this, w, cx| {
                    super::ask(this, LocalDialog::Delete(d.clone()), w, cx)
                })
                .danger(),
            );
            this.open_menu(ev.position, entries, cx);
        }),
    )
    .into_any_element()
}

/// Stop / Restart / Force confirmation.
pub fn power_dialog(app: &mut HermesApp, id: &str, p: LocalPower, cx: &mut Context<HermesApp>) -> AnyElement {
    let _ = app;
    let c = colors(cx);
    let m = LocalServers::get(cx);
    let Some(sid) = InstanceId::parse(id) else { return div().into_any_element() };
    let name = m.read(cx).server(&sid).map(|s| s.config.name.clone()).unwrap_or_default();
    let players = m.read(cx).runtime(&sid).map(|r| r.players.len()).unwrap_or(0);
    let (title_id, text_id, glyph) = match p {
        LocalPower::Kill => ("hub-kill-title", "local-kill-text", IconName::Zap),
        LocalPower::Restart => ("hub-restart-title", "local-restart-text", IconName::RotateCcw),
        LocalPower::Stop => ("hub-stop-title", "local-stop-text", IconName::Square),
    };
    let mut rows = Vec::new();
    if players > 0 {
        rows.push((IconName::Users, ta(cx, "hub-kill-players", crate::args![("count", players as i64)]), c.muted));
    }
    if p == LocalPower::Kill {
        rows.push((IconName::Lightbulb, t(cx, "local-kill-tip"), c.accent));
    }
    let mut buttons = Vec::new();
    if p == LocalPower::Kill {
        let s2 = sid.clone();
        buttons.push(
            btn(
                "local-confirm-stop-normal",
                ButtonKind::Secondary,
                Some(IconName::Square),
                t(cx, "hub-stop-normally"),
                cx,
                move |this, _, cx| {
                    super::super::dialog::close(this, cx);
                    run_power(&s2, LocalPower::Stop, cx);
                },
            )
            .into_any_element(),
        );
    }
    let label = t(
        cx,
        match p {
            LocalPower::Kill => "hub-kill-confirm",
            LocalPower::Restart => "hub-power-restart",
            LocalPower::Stop => "hub-power-stop",
        },
    );
    buttons.push(
        btn("local-confirm-ok", ButtonKind::Danger, Some(glyph), label, cx, move |this, _, cx| {
            super::super::dialog::close(this, cx);
            run_power(&sid, p, cx);
        })
        .into_any_element(),
    );
    let k = super::super::dialog::Confirm {
        glyph,
        fg: c.danger,
        bg: c.danger_soft,
        title: ta(cx, title_id, crate::args![("name", name)]),
        text: t(cx, text_id),
        extra: (!rows.is_empty()).then(|| super::super::dialog::info_box(rows, &c)),
        buttons,
    };
    super::super::dialog::confirm_frame("local-confirm-power", k, cx)
}

/// Navigates to a server's console (Hub rows, palette).
pub fn open(app: &mut HermesApp, id: &str, cx: &mut Context<HermesApp>) {
    app.navigate(Route::ServerHub(HubRoute::Local { id: id.to_owned(), tab: LocalTab::Console }), cx);
}
