//! "New local server" wizard (frames 39–43): type cards with badges and descriptions, version
//! and build (snapshots where the catalog has them), basics (name, port with conflict
//! detection, Java, RAM, icon, players, difficulty, game mode, start after creating), the EULA
//! (only when the version needs it; explicit checkbox, never pre-ticked) and the install as a
//! job with its steps and the live output of the first start. "Import folder" registers an
//! existing server folder.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, px,
};
use hermes_core::InstanceId;
use hermes_core::instance::JavaMode;
use hermes_local_servers::{GameVersion, ServerBuild, ServerJava, ServerKind};

use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::Services;
use crate::services::server_hub::local::{CreateRequest, InstallStep, LocalServers, LogEntry, StepState, toast_error};
use crate::services::server_hub::local_logic::{self as logic, TypeCard};
use crate::theme::colors;
use crate::ui::kit::{activatable, check_box, dropdown_menu, dropdown_trigger, float, radio_dot, segmented, stepper};
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, button, icon, icon_button, keycap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Type,
    Version,
    Basics,
    Eula,
    Install,
}

#[derive(Debug, Clone, PartialEq)]
enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

const DIFFICULTIES: [&str; 4] = ["peaceful", "easy", "normal", "hard"];
const GAMEMODES: [&str; 3] = ["survival", "creative", "adventure"];

pub struct Wizard {
    pub step: Step,
    card: usize,
    hybrid: ServerKind,
    versions: Load<Vec<GameVersion>>,
    version_filter: Entity<InputState>,
    snapshots: bool,
    version: Option<String>,
    builds: Load<Vec<ServerBuild>>,
    build: Option<String>,
    all_builds: bool,
    /// The chosen version needs the EULA (`None` while checking).
    eula_needed: Option<bool>,
    name: Entity<InputState>,
    port: Entity<InputState>,
    /// Port taken by another server: `(port, by)`.
    port_note: Option<(u16, String)>,
    memory_mb: u32,
    java_mode: JavaMode,
    max_players: u32,
    difficulty: usize,
    gamemode: usize,
    start_after: bool,
    whitelist: bool,
    icon: String,
    icon_png: Option<Vec<u8>>,
    eula_checked: bool,
    open_dropdown: Option<&'static str>,
    created: Option<InstanceId>,
    error: Option<SharedString>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

fn kind_of(card: TypeCard, hybrid: ServerKind) -> Option<ServerKind> {
    match card {
        TypeCard::Kind(k) => Some(k),
        TypeCard::Hybrid => Some(hybrid),
        TypeCard::Import => None,
    }
}

fn mock_versions() -> Vec<GameVersion> {
    ["1.21.4", "1.21.3", "1.21.1", "1.20.6", "1.20.4", "1.20.1", "1.19.4", "1.18.2", "1.17.1", "1.16.5"]
        .iter()
        .map(|id| GameVersion { id: (*id).into(), snapshot: false, java_major: Some(21) })
        .collect()
}

fn mock_builds() -> Vec<ServerBuild> {
    let now = time::OffsetDateTime::now_utc();
    [("232", 2), ("231", 5), ("230", 9), ("229", 12)]
        .iter()
        .enumerate()
        .map(|(i, (id, days))| ServerBuild {
            id: (*id).into(),
            stable: true,
            recommended: i == 0,
            time: (now - time::Duration::days(*days)).format(&time::format_description::well_known::Rfc3339).ok(),
            note: None,
        })
        .collect()
}

impl Wizard {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let version_filter = cx.new(|cx| InputState::new(window, cx));
        let name = cx.new(|cx| InputState::new(window, cx));
        let port = cx.new(|cx| InputState::new(window, cx));
        let (p1, p2) = (t(cx, "local-wizard-version-search"), t(cx, "local-wizard-name-placeholder"));
        version_filter.update(cx, |i, cx| i.set_placeholder(p1, window, cx));
        name.update(cx, |i, cx| i.set_placeholder(p2, window, cx));
        let subs = vec![
            cx.subscribe(&version_filter, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&name, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&port, |this: &mut Self, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.port_note = None;
                    cx.notify();
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        LocalServers::get(cx).update(cx, |m, cx| m.ensure_loaded(cx));
        let mut this = Self {
            step: Step::Type,
            card: 0,
            hybrid: ServerKind::ArclightNeoForge,
            versions: Load::Idle,
            version_filter,
            snapshots: false,
            version: None,
            builds: Load::Idle,
            build: None,
            all_builds: false,
            eula_needed: None,
            name,
            port,
            port_note: None,
            memory_mb: 4096,
            java_mode: JavaMode::Auto,
            max_players: 10,
            difficulty: 2,
            gamemode: 0,
            start_after: true,
            whitelist: false,
            icon: "server/grass".into(),
            icon_png: None,
            eula_checked: false,
            open_dropdown: None,
            created: None,
            error: None,
            focus,
            _subs: subs,
        };
        this.pick_port(window, cx);
        this
    }

    fn mock(cx: &App) -> bool {
        Services::get(cx).mock
    }

    fn card(&self) -> TypeCard {
        TypeCard::ALL[self.card.min(TypeCard::ALL.len() - 1)]
    }

    pub fn kind(&self) -> Option<ServerKind> {
        kind_of(self.card(), self.hybrid)
    }

    pub fn set_icon(&mut self, key: String, png: Option<Vec<u8>>, cx: &mut Context<Self>) {
        self.icon = key;
        self.icon_png = png;
        cx.notify();
    }

    /// The next free port, avoiding the other local servers (frame 41's notice).
    fn pick_port(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = LocalServers::get(cx);
        let servers: Vec<(u16, String)> =
            m.read(cx).servers.iter().map(|s| (s.config.port, s.config.name.clone())).collect();
        let taken: Vec<u16> = servers.iter().map(|s| s.0).collect();
        let mock = Self::mock(cx);
        let port = logic::next_free_port(logic::DEFAULT_PORT, &taken, |p| {
            !mock && hermes_local_servers::process::port_in_use(None, p)
        })
        .unwrap_or(logic::DEFAULT_PORT);
        self.port_note = (port != logic::DEFAULT_PORT).then(|| {
            let by = servers.iter().find(|s| s.0 == logic::DEFAULT_PORT).map(|s| s.1.clone()).unwrap_or_default();
            (logic::DEFAULT_PORT, by)
        });
        self.port.update(cx, |i, cx| i.set_value(port.to_string(), window, cx));
    }

    fn load_versions(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = self.kind() else { return };
        if Self::mock(cx) {
            self.versions = Load::Ready(mock_versions());
            self.select_version(Some("1.21.4".into()), cx);
            return;
        }
        let Some(catalog) = LocalServers::get(cx).read(cx).catalog() else { return };
        self.versions = Load::Loading;
        let snapshots = self.snapshots && logic::supports_snapshots(kind);
        let task = crate::rt::spawn(cx, async move { catalog.game_versions(kind, snapshots).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |w, cx| {
                if w.kind() != Some(kind) {
                    return;
                }
                match r {
                    Ok(Ok(v)) => {
                        let first = v.iter().find(|g| !g.snapshot).or(v.first()).map(|g| g.id.clone());
                        w.versions = Load::Ready(v);
                        if w.version.is_none() {
                            w.select_version(first, cx);
                        }
                    }
                    Ok(Err(e)) => {
                        w.versions = Load::Failed(cx.global::<I18n>().message(&hermes_core::Localize::message(&e)))
                    }
                    Err(e) => w.versions = Load::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_version(&mut self, version: Option<String>, cx: &mut Context<Self>) {
        self.version = version.clone();
        self.build = None;
        self.eula_needed = None;
        let (Some(kind), Some(game)) = (self.kind(), version) else { return };
        if Self::mock(cx) {
            self.builds =
                if kind == ServerKind::Vanilla { Load::Ready(Vec::new()) } else { Load::Ready(mock_builds()) };
            self.build = (kind != ServerKind::Vanilla).then(|| "232".to_owned());
            self.eula_needed = Some(hermes_local_servers::eula::eula_required(&game, None));
            cx.notify();
            return;
        }
        let Some(catalog) = LocalServers::get(cx).read(cx).catalog() else { return };
        self.builds = Load::Loading;
        let (c1, g1) = (catalog.clone(), game.clone());
        let builds = crate::rt::spawn(cx, async move { c1.builds(kind, &g1).await });
        let release = crate::rt::spawn(cx, async move { catalog.release_time(&game).await });
        let wanted = self.version.clone();
        cx.spawn(async move |this, cx| {
            let b = builds.await;
            let rt = release.await.ok().flatten();
            let _ = this.update(cx, |w, cx| {
                if w.version != wanted {
                    return;
                }
                let game = wanted.clone().unwrap_or_default();
                w.eula_needed = Some(hermes_local_servers::eula::eula_required(&game, rt.as_deref()));
                match b {
                    Ok(Ok(list)) => {
                        w.build = list
                            .iter()
                            .find(|b| b.recommended)
                            .or(list.iter().find(|b| b.stable))
                            .or(list.first())
                            .map(|b| b.id.clone());
                        w.builds = Load::Ready(list);
                    }
                    Ok(Err(e)) => {
                        w.builds = Load::Failed(cx.global::<I18n>().message(&hermes_core::Localize::message(&e)))
                    }
                    Err(e) => w.builds = Load::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn steps(&self) -> Vec<Step> {
        let mut v = vec![Step::Type, Step::Version, Step::Basics];
        if self.eula_needed != Some(false) {
            v.push(Step::Eula);
        }
        v.push(Step::Install);
        v
    }

    fn can_next(&self, cx: &App) -> bool {
        match self.step {
            Step::Type => true,
            Step::Version => {
                self.version.is_some() && matches!(self.builds, Load::Ready(_)) && self.eula_needed.is_some()
            }
            Step::Basics => {
                !self.name.read(cx).value().trim().is_empty()
                    && logic::parse_port(&self.port.read(cx).value()).is_some()
            }
            Step::Eula => self.eula_checked,
            Step::Install => false,
        }
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_next(cx) {
            return;
        }
        self.error = None;
        match self.step {
            Step::Type => {
                if self.card() == TypeCard::Import {
                    self.import(window, cx);
                    return;
                }
                self.step = Step::Version;
                if !matches!(self.versions, Load::Ready(_) | Load::Loading) {
                    self.load_versions(cx);
                }
            }
            Step::Version => {
                if let Some(kind) = self.kind() {
                    self.memory_mb = logic::default_memory_mb(kind, self.max_players, super::settings::ram_gb());
                }
                self.step = Step::Basics;
                self.name.update(cx, |i, cx| i.focus(window, cx));
            }
            Step::Basics => {
                if self.eula_needed == Some(true) {
                    self.step = Step::Eula;
                } else {
                    self.create(cx);
                }
            }
            Step::Eula => self.create(cx),
            Step::Install => {}
        }
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.step = match self.step {
            Step::Version => Step::Type,
            Step::Basics => Step::Version,
            Step::Eula => Step::Basics,
            s => s,
        };
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let (Some(kind), Some(game)) = (self.kind(), self.version.clone()) else { return };
        let Some(port) = logic::parse_port(&self.port.read(cx).value()) else { return };
        let req = CreateRequest {
            name: self.name.read(cx).value().trim().to_owned(),
            kind,
            game,
            build: self.build.clone(),
            port,
            java: ServerJava {
                mode: self.java_mode,
                max_memory_mb: self.memory_mb,
                min_memory_mb: 1024.min(self.memory_mb),
                ..ServerJava::default()
            },
            max_players: self.max_players,
            difficulty: DIFFICULTIES[self.difficulty].into(),
            gamemode: GAMEMODES[self.gamemode].into(),
            whitelist: self.whitelist,
            start_after: self.start_after,
            eula_accepted: self.eula_needed == Some(true) && self.eula_checked,
            icon: Some(self.icon.clone()),
            icon_png: self.icon_png.clone().or_else(|| super::icon::render_png(&self.icon, cx)),
        };
        let m = LocalServers::get(cx);
        match m.update(cx, |m, cx| m.create(req, cx)) {
            Ok(id) => {
                self.created = Some(id);
                self.step = Step::Install;
            }
            Err(e) => self.error = Some(cx.global::<I18n>().message(&e.message).into()),
        }
        cx.notify();
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        let shell = cx.try_global::<crate::services::missing_files::ShellHandle>().map(|s| s.0.clone());
        if let Some(shell) = shell {
            let _ = shell.update(cx, |app, cx| {
                super::close_dialog(app, cx);
                pick_and_import(cx);
            });
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(shell) = cx.try_global::<crate::services::missing_files::ShellHandle>().map(|s| s.0.clone()) {
            let created = self.created.clone();
            let _ = shell.update(cx, |app, cx| {
                super::close_dialog(app, cx);
                if let Some(id) = created {
                    super::page::open(app, id.as_str(), cx);
                }
            });
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        if self.step == Step::Type && matches!(key, "left" | "right" | "up" | "down") {
            self.card = logic::grid_move(self.card, TypeCard::ALL.len(), 3, key);
            self.versions = Load::Idle;
            self.version = None;
            cx.notify();
            cx.stop_propagation();
        } else if key == "enter" && !ev.keystroke.modifiers.shift && self.step != Step::Install {
            self.next(window, cx);
        }
    }

    /// Mock screenshots: jumps to a step with sample values.
    pub fn mock_step(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        if step == 0 {
            return;
        }
        self.versions = Load::Ready(mock_versions());
        self.select_version(Some("1.21.4".into()), cx);
        self.step = Step::Version;
        if step >= 2 {
            self.name.update(cx, |i, cx| i.set_value("Survival Família", window, cx));
            self.port.update(cx, |i, cx| i.set_value("25568", window, cx));
            self.port_note = Some((25565, "Snapshots".into()));
            self.step = Step::Basics;
        }
        if step >= 3 {
            self.eula_needed = Some(true);
            self.step = Step::Eula;
        }
        if step >= 4 {
            self.eula_checked = true;
            self.create(cx);
        }
        cx.notify();
    }
}

/// "Import folder": picks a folder and registers it.
pub fn import_folder(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) {
    let _ = (app, window);
    pick_and_import(cx);
}

fn pick_and_import(cx: &mut App) {
    let title = t(cx, "local-import-title").to_string();
    let m = LocalServers::get(cx);
    if m.read(cx).mock {
        crate::ui::server_hub::toast_info(hermes_core::Message::new("toast-mock-action"), cx);
        return;
    }
    cx.spawn(async move |cx| {
        let Some(dir) = rfd::AsyncFileDialog::new().set_title(title).pick_folder().await else { return };
        let path: PathBuf = dir.path().to_path_buf();
        let task = cx.update(|cx| m.update(cx, |m, cx| m.import_folder(path, cx)));
        let r = task.await;
        cx.update(|cx| match r {
            Ok(id) => {
                if let Some(shell) = cx.try_global::<crate::services::missing_files::ShellHandle>().map(|s| s.0.clone())
                {
                    let _ = shell.update(cx, |app, cx| super::page::open(app, id.as_str(), cx));
                }
            }
            Err(e) => toast_error(&e, cx),
        });
    })
    .detach();
}

/// LAN address of this PC (no packet is sent: a UDP "connect" only picks the route). Mock mode
/// shows a sample address.
fn lan_ip(mock: bool) -> Option<String> {
    if mock {
        return Some("192.168.0.12".into());
    }
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then(|| ip.to_string())
}

// ---------------------------------------------------------------------------
// Rendering

fn badge(label: SharedString, glyph: Option<IconName>, fg: gpui_kit::Hsla, bg: gpui_kit::Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(20.))
        .px(px(6.))
        .rounded(px(4.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.))
        .when_some(glyph, |d, g| d.child(icon(g, 11., fg)))
        .child(label)
}

fn type_glyph(card: TypeCard) -> (IconName, usize) {
    match card {
        TypeCard::Kind(ServerKind::Paper) => (IconName::Feather, 2),
        TypeCard::Kind(ServerKind::Purpur) => (IconName::Sparkle, 6),
        TypeCard::Kind(ServerKind::Folia) => (IconName::Layers, 4),
        TypeCard::Kind(ServerKind::Vanilla) => (IconName::Box, 7),
        TypeCard::Kind(ServerKind::Fabric) => (IconName::Scroll, 8),
        TypeCard::Kind(ServerKind::NeoForge) => (IconName::Anvil, 1),
        TypeCard::Kind(_) => (IconName::Hammer, 3),
        TypeCard::Hybrid => (IconName::Combine, 5),
        TypeCard::Import => (IconName::FolderInput, 3),
    }
}

impl Wizard {
    fn header(&self, cx: &mut Context<Self>) -> Div {
        let c = colors(cx);
        let subtitle: SharedString = match (self.step, self.kind(), &self.version) {
            (Step::Type, _, _) | (_, None, _) => t(cx, "local-wizard-subtitle"),
            (Step::Version, Some(k), _) | (_, Some(k), None) => {
                ta(cx, "local-wizard-subtitle-kind", crate::args![("kind", k.display_name())])
            }
            (_, Some(k), Some(v)) => {
                ta(cx, "local-wizard-subtitle-kind", crate::args![("kind", format!("{} {v}", k.display_name()))])
            }
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(20.))
            .py(px(14.))
            .border_b_1()
            .border_color(c.border)
            .child(crate::ui::server_hub::tile(IconName::HardDriveDownload, 36., c.accent, c.surface2))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(
                        div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-wizard-title")),
                    )
                    .child(div().text_size(px(12.)).text_color(c.muted).child(subtitle)),
            )
            .child(keycap("Esc", &c))
            .child(
                icon_button("local-wizard-close", IconName::X, 30., false, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
    }

    fn stepper_bar(&self, cx: &mut Context<Self>) -> Div {
        let c = colors(cx);
        let steps = self.steps();
        let current = steps.iter().position(|s| *s == self.step).unwrap_or(0);
        let label = |s: Step| match s {
            Step::Type => "local-step-type",
            Step::Version => "local-step-version",
            Step::Basics => "local-step-basics",
            Step::Eula => "local-step-eula",
            Step::Install => "local-step-install",
        };
        let mut bar =
            div().flex().items_center().gap(px(10.)).px(px(20.)).h(px(48.)).border_b_1().border_color(c.border);
        for (i, s) in steps.iter().enumerate() {
            let done = i < current;
            let active = i == current;
            let dot_el = div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(22.))
                .rounded(px(11.))
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .map(|d| {
                    if done {
                        d.bg(c.success).child(icon(IconName::Check, 13., c.accent_fg))
                    } else if active {
                        d.bg(c.accent).text_color(c.accent_fg).child((i + 1).to_string())
                    } else {
                        d.border_1().border_color(c.border_strong).text_color(c.muted).child((i + 1).to_string())
                    }
                });
            if i > 0 {
                bar = bar.child(div().flex_1().h(px(1.)).bg(if done || active { c.muted } else { c.border }));
            }
            bar = bar.child(
                div().flex().items_center().gap(px(8.)).child(dot_el).child(
                    div()
                        .text_color(if active { c.text } else { c.muted })
                        .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(t(cx, label(*s))),
                ),
            );
        }
        bar
    }

    fn type_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let cards: Vec<AnyElement> = TypeCard::ALL
            .iter()
            .enumerate()
            .map(|(i, card)| {
                let active = i == self.card;
                let (glyph, grad) = type_glyph(*card);
                let title: SharedString = match card {
                    TypeCard::Kind(k) => k.display_name().into(),
                    TypeCard::Hybrid => t(cx, "local-type-hybrid"),
                    TypeCard::Import => t(cx, "local-type-import"),
                };
                let mut badges: Vec<Div> = Vec::new();
                match card {
                    TypeCard::Kind(k) => {
                        let content = k.content();
                        if content.plugins {
                            badges.push(badge(
                                t(cx, "local-tab-plugins"),
                                Some(IconName::Puzzle),
                                c.accent,
                                c.accent_soft,
                            ));
                        } else if content.mods {
                            badges.push(badge(
                                t(cx, "local-tab-mods"),
                                Some(IconName::Package),
                                c.accent,
                                c.accent_soft,
                            ));
                        } else {
                            badges.push(badge(
                                t(cx, "local-badge-vanilla"),
                                Some(IconName::CircleSlash),
                                c.muted,
                                c.surface2,
                            ));
                        }
                        if *k == ServerKind::Paper {
                            badges.push(badge(
                                t(cx, "local-recommended"),
                                Some(IconName::Star),
                                c.success,
                                c.success_soft,
                            ));
                        }
                        if *k == ServerKind::Folia {
                            badges.push(badge(
                                t(cx, "local-badge-few-plugins"),
                                Some(IconName::TriangleAlert),
                                c.warning,
                                c.warning_soft,
                            ));
                        }
                    }
                    TypeCard::Hybrid => {
                        badges.push(badge(
                            t(cx, "local-tab-plugins-mods"),
                            Some(IconName::Blocks),
                            c.accent,
                            c.accent_soft,
                        ));
                        badges.push(badge(
                            t(cx, "local-badge-experimental"),
                            Some(IconName::FlaskConical),
                            c.warning,
                            c.warning_soft,
                        ));
                    }
                    TypeCard::Import => {
                        badges.push(badge(t(cx, "local-badge-any"), Some(IconName::ScanSearch), c.muted, c.surface2))
                    }
                }
                let el = div()
                    .id(("local-type-card", i))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w_0()
                    .h(px(128.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if active { c.accent } else { c.border })
                    .bg(if active { c.accent_soft } else { c.surface })
                    .cursor_pointer()
                    .hover(move |s| s.border_color(if active { c.accent } else { c.border_strong }))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.))
                            .child(super::icon::glyph_tile(glyph, grad, 34., 8.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(4.))
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                    .child(div().flex().flex_wrap().gap(px(4.)).children(badges)),
                            )
                            .child(radio_dot(active, &c)),
                    )
                    .child(div().text_size(px(12.)).text_color(c.muted).line_clamp(2).child(t(cx, card.desc_id())));
                activatable(el, cx, move |this: &mut Self, _, cx| {
                    if this.card != i {
                        this.card = i;
                        this.versions = Load::Idle;
                        this.version = None;
                    }
                    cx.notify();
                })
                .into_any_element()
            })
            .collect();
        let mut grid = div().flex().flex_col().gap(px(12.));
        let mut it = cards.into_iter();
        for _ in 0..3 {
            let row: Vec<AnyElement> = it.by_ref().take(3).collect();
            grid = grid.child(div().flex().gap(px(12.)).children(row));
        }
        // Hybrid flavours (the card stays one; the choice shows under the grid).
        // The choice is inline (wrapping pills), not a dropdown: a menu at the bottom of the dialog
        // would open past the window edge.
        let hybrid_pick = (self.card() == TypeCard::Hybrid).then(|| {
            let current = self.hybrid;
            let label = t(cx, "local-hybrid-pick");
            let pills = logic::HYBRIDS.iter().enumerate().map(|(i, &kind)| {
                let selected = kind == current;
                let pill = div()
                    .id(gpui_kit::ElementId::NamedInteger("local-hybrid-pill".into(), i as u64))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if selected { c.accent } else { c.border })
                    .bg(if selected { c.accent_soft } else { c.surface })
                    .text_size(px(13.))
                    .text_color(if selected { c.text } else { c.muted })
                    .when(selected, |d| d.child(icon(IconName::Check, 13., c.accent)))
                    .child(kind.display_name());
                activatable(pill, cx, move |this: &mut Self, _, cx| {
                    if this.hybrid != kind {
                        this.hybrid = kind;
                        this.versions = Load::Idle;
                        this.version = None;
                        cx.notify();
                    }
                })
                .into_any_element()
            });
            let pills: Vec<AnyElement> = pills.collect();
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .child(div().flex_none().pt(px(6.)).text_color(c.muted).child(label))
                .child(div().flex().flex_wrap().flex_1().min_w_0().gap(px(8.)).children(pills))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(20.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(cx, "local-wizard-which-type")),
                    )
                    .child(
                        div()
                            .w(px(500.))
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .text_right()
                            .child(t(cx, "local-wizard-type-note")),
                    ),
            )
            .child(grid)
            .children(hybrid_pick)
            .into_any_element()
    }

    fn version_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let kind = self.kind().unwrap_or(ServerKind::Paper);
        let q = self.version_filter.read(cx).value().to_lowercase();
        let list: AnyElement = match &self.versions {
            Load::Ready(v) => {
                let lines: Vec<String> = {
                    let mut seen = Vec::new();
                    for g in v.iter().filter(|g| !g.snapshot) {
                        if let Some(l) = logic::minor_line(&g.id)
                            && !seen.contains(&l)
                        {
                            seen.push(l);
                        }
                        if seen.len() >= 2 {
                            break;
                        }
                    }
                    seen
                };
                let mut col = div().flex().flex_col().gap(px(2.));
                let mut last_group: Option<Option<String>> = None;
                let newest = v.iter().find(|g| !g.snapshot).map(|g| g.id.clone());
                for (i, g) in
                    v.iter().enumerate().filter(|(_, g)| q.is_empty() || g.id.to_lowercase().contains(&q)).take(300)
                {
                    let group =
                        if g.snapshot { Some("snapshots".to_owned()) } else { logic::version_group(&g.id, &lines) };
                    if last_group.as_ref() != Some(&group) {
                        let label: SharedString = match &group {
                            Some(s) if s == "snapshots" => t(cx, "local-version-snapshots"),
                            Some(l) => l.clone().into(),
                            None => t(cx, "local-version-older"),
                        };
                        col = col.child(
                            div()
                                .px(px(12.))
                                .pt(px(8.))
                                .pb(px(2.))
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.subtle)
                                .child(SharedString::from(label.to_uppercase())),
                        );
                        last_group = Some(group);
                    }
                    let active = self.version.as_deref() == Some(g.id.as_str());
                    let id = g.id.clone();
                    let popular = matches!(g.id.as_str(), "1.21.1" | "1.20.1" | "1.12.2" | "1.7.10");
                    let el = div()
                        .id(("local-version", i))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(34.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if active { c.accent } else { gpui_kit::transparent_black() })
                        .when(active, |d| d.bg(c.accent_soft))
                        .when(!active, |d| d.hover(move |s| s.bg(c.surface2)))
                        .cursor_pointer()
                        .child(radio_dot(active, &c))
                        .child(div().font_weight(FontWeight::MEDIUM).child(g.id.clone()))
                        .when(newest.as_deref() == Some(g.id.as_str()), |d| {
                            d.child(badge(
                                t(cx, "local-version-newest"),
                                Some(IconName::Star),
                                c.success,
                                c.success_soft,
                            ))
                        })
                        .when(popular, |d| d.child(badge(t(cx, "local-version-popular"), None, c.muted, c.surface2)))
                        .when(g.snapshot, |d| {
                            d.child(badge(
                                t(cx, "local-version-snapshot"),
                                Some(IconName::FlaskConical),
                                c.warning,
                                c.warning_soft,
                            ))
                        });
                    col = col.child(activatable(el, cx, move |this: &mut Self, _, cx| {
                        this.select_version(Some(id.clone()), cx)
                    }));
                }
                div()
                    .id("local-version-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(6.))
                    .child(col)
                    .into_any_element()
            }
            Load::Failed(e) => crate::ui::kit::banner(crate::ui::kit::Tone::Danger, e.clone().into(), None, &c)
                .m(px(10.))
                .into_any_element(),
            _ => div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(crate::ui::widgets::spinner(20., c.muted))
                .into_any_element(),
        };
        let snap_ok = logic::supports_snapshots(kind);
        let snapshots = self.snapshots;
        let left = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .w(px(520.))
            .flex_none()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div().flex_1().child(
                            Input::new(&self.version_filter)
                                .prefix(icon(IconName::Search, 14., c.muted))
                                .suffix(keycap("Ctrl F", &c)),
                        ),
                    )
                    .child(
                        toggle_switch("local-snapshots")
                            .checked(snapshots && snap_ok)
                            .disabled(!snap_ok)
                            .label(t(cx, "local-version-show-snapshots"))
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.snapshots = *on;
                                this.versions = Load::Idle;
                                this.load_versions(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(div().flex().flex_col().h(px(380.)).rounded(px(10.)).border_1().border_color(c.border).child(list))
            .child(div().text_size(px(12.)).text_color(c.subtle).child(if snap_ok {
                t(cx, "local-version-note-vanilla")
            } else {
                ta(cx, "local-version-note", crate::args![("kind", kind.display_name())])
            }));

        // Builds.
        let builds: AnyElement = match &self.builds {
            Load::Ready(list) if list.is_empty() => div()
                .p(px(14.))
                .text_size(px(12.))
                .text_color(c.muted)
                .child(t(cx, "local-build-none"))
                .into_any_element(),
            Load::Ready(list) => {
                let all = self.all_builds;
                let rows: Vec<AnyElement> = list
                    .iter()
                    .filter(|b| all || b.stable)
                    .take(if all { 50 } else { 6 })
                    .enumerate()
                    .map(|(i, b)| {
                        let active = self.build.as_deref() == Some(b.id.as_str());
                        let id = b.id.clone();
                        let when = b
                            .time
                            .as_deref()
                            .and_then(|t| {
                                time::OffsetDateTime::parse(t, &time::format_description::well_known::Rfc3339).ok()
                            })
                            .map(|at| crate::ui::server_hub::ago(at.unix_timestamp(), cx))
                            .unwrap_or_default();
                        let label: SharedString = if b.recommended {
                            t(cx, "local-build-recommended")
                        } else if b.stable {
                            t(cx, "local-build-stable")
                        } else {
                            t(cx, "local-build-experimental")
                        };
                        let (fg, bg) = if b.recommended {
                            (c.success, c.success_soft)
                        } else if b.stable {
                            (c.muted, c.surface2)
                        } else {
                            (c.warning, c.warning_soft)
                        };
                        let el = div()
                            .id(("local-build", i))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(10.))
                            .h(px(36.))
                            .px(px(12.))
                            .when(i > 0, |d| d.border_t_1().border_color(c.border))
                            .when(active, |d| d.bg(c.accent_soft))
                            .cursor_pointer()
                            .child(radio_dot(active, &c))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("#{}", b.id)))
                            .child(badge(label, None, fg, bg))
                            .when_some(b.note.clone(), |d, n| {
                                d.child(div().text_size(px(11.)).text_color(c.subtle).truncate().child(n))
                            })
                            .child(div().flex_1())
                            .child(div().text_size(px(12.)).text_color(c.muted).child(when));
                        activatable(el, cx, move |this: &mut Self, _, cx| {
                            this.build = Some(id.clone());
                            cx.notify();
                        })
                        .into_any_element()
                    })
                    .collect();
                // Long build lists (e.g. Youer, "All builds") scroll inside a bounded box.
                div()
                    .id("local-build-list")
                    .flex()
                    .flex_col()
                    .max_h(px(252.))
                    .overflow_y_scroll()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(c.border)
                    .children(rows)
                    .into_any_element()
            }
            Load::Failed(e) => {
                crate::ui::kit::banner(crate::ui::kit::Tone::Danger, e.clone().into(), None, &c).into_any_element()
            }
            _ => div().p(px(14.)).child(crate::ui::widgets::spinner(16., c.muted)).into_any_element(),
        };
        let java_major = match &self.versions {
            Load::Ready(v) => v.iter().find(|g| Some(&g.id) == self.version.as_ref()).and_then(|g| g.java_major),
            _ => None,
        }
        .unwrap_or_else(|| crate::ui::new_instance_view::guess_java(self.version.as_deref().unwrap_or("1.21")));
        let content = kind.content();
        let info_row = |glyph: IconName, grad: usize, title: SharedString, desc: SharedString, tag: Div| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .p(px(12.))
                .child(super::icon::glyph_tile(glyph, grad, 30., 7.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(desc)),
                )
                .child(tag)
        };
        let version_short = self.version.clone().unwrap_or_default();
        let summary = format!(
            "{} {}{}",
            kind.display_name(),
            version_short,
            self.build.as_ref().map(|b| format!(" · build #{b}")).unwrap_or_default()
        );
        let right = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(ta(
                        cx,
                        "local-build-title",
                        crate::args![("kind", kind.display_name())],
                    )))
                    .child(segmented(
                        "local-build-filter",
                        vec![
                            (t(cx, "local-build-stable-tab"), !self.all_builds, true),
                            (t(cx, "local-build-all-tab"), self.all_builds, true),
                        ],
                        false,
                        cx,
                        |this: &mut Self, i, _, cx| {
                            this.all_builds = i == 1;
                            cx.notify();
                        },
                    )),
            )
            .child(builds)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(c.border)
                    .child(info_row(
                        IconName::Coffee,
                        0,
                        ta(cx, "local-java-n", crate::args![("major", i64::from(java_major))]),
                        t(cx, "local-java-auto-desc"),
                        badge(t(cx, "local-java-auto"), Some(IconName::Download), c.accent, c.accent_soft),
                    ))
                    .when(content.plugins || content.mods, |d| {
                        d.child(div().h(px(1.)).bg(c.border)).child(info_row(
                            if content.plugins { IconName::Puzzle } else { IconName::Package },
                            2,
                            t(cx, super::content_label_id(content)),
                            ta(
                                cx,
                                if content.plugins { "local-plugins-compat" } else { "local-mods-compat" },
                                crate::args![("game", version_short.clone())],
                            ),
                            badge(
                                kind.modrinth_plugin_loaders()
                                    .iter()
                                    .chain(kind.modrinth_mod_loaders())
                                    .take(2)
                                    .cloned()
                                    .collect::<Vec<_>>()
                                    .join(" · ")
                                    .into(),
                                None,
                                c.muted,
                                c.surface2,
                            ),
                        ))
                    }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(c.bg)
                    .border_1()
                    .border_color(c.border)
                    .child(super::icon::glyph_tile(type_glyph(self.card()).0, type_glyph(self.card()).1, 28., 7.))
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(summary))
                    .child(activatable(
                        div()
                            .id("local-change-type")
                            .text_color(c.accent)
                            .cursor_pointer()
                            .child(t(cx, "local-change-type")),
                        cx,
                        |this: &mut Self, _, cx| {
                            this.step = Step::Type;
                            cx.notify();
                        },
                    )),
            );
        div().flex().gap(px(20.)).p(px(20.)).h(px(470.)).child(left).child(right).into_any_element()
    }

    fn basics_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let kind = self.kind().unwrap_or(ServerKind::Paper);
        let root = LocalServers::get(cx).read(cx).servers_root();
        let slug: String = self
            .name
            .read(cx)
            .value()
            .to_lowercase()
            .chars()
            .map(|ch| if ch.is_alphanumeric() { ch } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_owned();
        let folder = root.join(if slug.is_empty() { "…".to_owned() } else { slug });
        let (lo, hi) = logic::recommended_memory_gb(kind, self.max_players);
        let gb = self.memory_mb / 1024;
        let in_range = gb >= lo && gb <= hi;
        let ram = super::settings::ram_gb();
        let max_gb = logic::memory_slider_max_gb(ram);
        let java_open = self.open_dropdown == Some("java");
        let java_items = [(JavaMode::Auto, "local-java-auto-long"), (JavaMode::Managed, "local-java-managed-long")];
        let java_label =
            java_items.iter().find(|(m, _)| *m == self.java_mode).map(|(_, l)| t(cx, l)).unwrap_or_default();
        let diff_open = self.open_dropdown == Some("difficulty");
        let field = |label: SharedString, sub: Option<&'static str>, body: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.)).child(label))
                        .when_some(sub, |d, s| d.child(div().text_size(px(11.)).text_color(c.subtle).child(s))),
                )
                .child(body)
        };
        let port_note = self.port_note.clone().map(|(taken, by)| {
            let chosen = self.port.read(cx).value().to_string();
            crate::ui::kit::banner(
                crate::ui::kit::Tone::Warning,
                ta(
                    cx,
                    "local-port-taken-note",
                    crate::args![("port", taken.to_string()), ("name", by), ("chosen", chosen)],
                ),
                None,
                &c,
            )
        });
        let left = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .flex_1()
            .min_w_0()
            .child(field(t(cx, "local-settings-name"), None, Input::new(&self.name).into_any_element()))
            .child(field(
                t(cx, "local-settings-folder"),
                None,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(36.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .bg(c.bg)
                            .border_1()
                            .border_color(c.border)
                            .child(icon(IconName::Folder, 14., c.muted))
                            .child(div().truncate().text_color(c.muted).child(folder.display().to_string())),
                    )
                    .child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "local-folder-note")))
                    .into_any_element(),
            ))
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .child(div().w(px(150.)).child(field(
                        t(cx, "local-col-port"),
                        Some("server-port"),
                        Input::new(&self.port).into_any_element(),
                    )))
                    .child(
                        div().flex_1().child(field(
                            t(cx, "local-settings-java-mode"),
                            None,
                            div()
                                .relative()
                                .child(dropdown_trigger(
                                    "local-wizard-java",
                                    Some(IconName::Coffee),
                                    java_label,
                                    java_open,
                                    cx,
                                    |this: &mut Self, _, cx| {
                                        this.open_dropdown =
                                            if this.open_dropdown == Some("java") { None } else { Some("java") };
                                        cx.notify();
                                    },
                                ))
                                .when(java_open, |d| {
                                    d.child(float(dropdown_menu(
                                        "local-wizard-java-menu",
                                        java_items.iter().map(|(m, l)| (t(cx, l), *m == self.java_mode)).collect(),
                                        cx,
                                        move |this: &mut Self, i, _, cx| {
                                            this.java_mode = java_items[i].0;
                                            this.open_dropdown = None;
                                            cx.notify();
                                        },
                                    )))
                                })
                                .into_any_element(),
                        )),
                    ),
            )
            .children(port_note)
            .child(field(
                t(cx, "local-settings-memory"),
                None,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(stepper(
                                "local-wizard-mem",
                                format!("{} GB", self.memory_mb / 1024).into(),
                                cx,
                                move |this: &mut Self, d, _, cx| {
                                    this.memory_mb = (this.memory_mb as i64 + i64::from(d) * 1024)
                                        .clamp(1024, i64::from(max_gb) * 1024)
                                        as u32;
                                    cx.notify();
                                },
                            ))
                            .when(in_range, |d| {
                                d.child(badge(
                                    t(cx, "local-recommended"),
                                    Some(IconName::Check),
                                    c.success,
                                    c.success_soft,
                                ))
                            }),
                    )
                    .child(div().text_size(px(12.)).text_color(c.muted).child(match ram {
                        Some(total) => ta(
                            cx,
                            "local-memory-note",
                            crate::args![
                                ("kind", kind.display_name()),
                                ("players", i64::from(self.max_players)),
                                ("lo", i64::from(lo)),
                                ("hi", i64::from(hi)),
                                ("total", i64::from(total))
                            ],
                        ),
                        None => ta(
                            cx,
                            "local-memory-note-unknown",
                            crate::args![
                                ("kind", kind.display_name()),
                                ("players", i64::from(self.max_players)),
                                ("lo", i64::from(lo)),
                                ("hi", i64::from(hi))
                            ],
                        ),
                    }))
                    .into_any_element(),
            ));
        let icon_key = self.icon.clone();
        let right = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .w(px(300.))
            .flex_none()
            .child(field(
                t(cx, "local-settings-icon"),
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(super::icon::key_art(&icon_key, 56., 12., cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(activatable(
                                button(
                                    "local-wizard-icon",
                                    ButtonKind::Secondary,
                                    Some(IconName::Image),
                                    t(cx, "local-change-icon"),
                                    true,
                                    cx,
                                )
                                .border_1()
                                .border_color(c.border),
                                cx,
                                |_this: &mut Self, w, cx| {
                                    if let Some(shell) = cx
                                        .try_global::<crate::services::missing_files::ShellHandle>()
                                        .map(|s| s.0.clone())
                                    {
                                        let _ = shell.update(cx, |app, cx| {
                                            super::open_icon_picker(app, super::IconTarget::Wizard, w, cx)
                                        });
                                    }
                                },
                            ))
                            .child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-icon-becomes"))),
                    )
                    .into_any_element(),
            ))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        div().flex_1().child(field(
                            t(cx, "local-wizard-max-players"),
                            None,
                            stepper(
                                "local-wizard-players",
                                self.max_players.to_string().into(),
                                cx,
                                |this: &mut Self, d, _, cx| {
                                    this.max_players = (this.max_players as i64 + i64::from(d)).clamp(1, 500) as u32;
                                    cx.notify();
                                },
                            )
                            .into_any_element(),
                        )),
                    )
                    .child(
                        div().w(px(130.)).child(field(
                            t(cx, "local-wizard-difficulty"),
                            None,
                            div()
                                .relative()
                                .child(dropdown_trigger(
                                    "local-wizard-diff",
                                    None,
                                    t(cx, &format!("local-difficulty-{}", DIFFICULTIES[self.difficulty])),
                                    diff_open,
                                    cx,
                                    |this: &mut Self, _, cx| {
                                        this.open_dropdown = if this.open_dropdown == Some("difficulty") {
                                            None
                                        } else {
                                            Some("difficulty")
                                        };
                                        cx.notify();
                                    },
                                ))
                                .when(diff_open, |d| {
                                    d.child(float(dropdown_menu(
                                        "local-wizard-diff-menu",
                                        DIFFICULTIES
                                            .iter()
                                            .enumerate()
                                            .map(|(i, k)| {
                                                (t(cx, &format!("local-difficulty-{k}")), i == self.difficulty)
                                            })
                                            .collect(),
                                        cx,
                                        |this: &mut Self, i, _, cx| {
                                            this.difficulty = i;
                                            this.open_dropdown = None;
                                            cx.notify();
                                        },
                                    )))
                                })
                                .into_any_element(),
                        )),
                    ),
            )
            .child(field(
                t(cx, "local-wizard-gamemode"),
                None,
                segmented(
                    "local-wizard-gamemode",
                    GAMEMODES
                        .iter()
                        .enumerate()
                        .map(|(i, g)| (t(cx, &format!("local-gamemode-{g}")), i == self.gamemode, true))
                        .collect(),
                    true,
                    cx,
                    |this: &mut Self, i, _, cx| {
                        this.gamemode = i;
                        cx.notify();
                    },
                )
                .into_any_element(),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(c.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(14.))
                            .h(px(44.))
                            .child(div().flex_1().child(t(cx, "local-wizard-start-after")))
                            .child(toggle_switch("local-wizard-start").checked(self.start_after).on_click(
                                cx.listener(|this, on: &bool, _, cx| {
                                    this.start_after = *on;
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(14.))
                            .h(px(44.))
                            .border_t_1()
                            .border_color(c.border)
                            .child(div().flex_1().child(t(cx, "local-wizard-whitelist")))
                            .child(toggle_switch("local-wizard-whitelist").checked(self.whitelist).on_click(
                                cx.listener(|this, on: &bool, _, cx| {
                                    this.whitelist = *on;
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "local-wizard-later")));
        div().flex().gap(px(24.)).p(px(20.)).child(left).child(right).into_any_element()
    }

    fn eula_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let checked = self.eula_checked;
        let check = activatable(
            div()
                .id("local-wizard-eula-check")
                .flex()
                .items_center()
                .gap(px(14.))
                .p(px(14.))
                .rounded(px(10.))
                .bg(c.bg)
                .border_2()
                .border_color(if checked { c.accent } else { c.accent.opacity(0.6) })
                .cursor_pointer()
                .child(check_box(checked, &c).size(px(20.)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-eula-accept")))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "local-eula-required-hint"))),
                ),
            cx,
            |this: &mut Self, _, cx| {
                this.eula_checked = !this.eula_checked;
                cx.notify();
            },
        );
        div()
            .flex()
            .justify_center()
            .p(px(28.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .w(px(600.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(14.))
                            .child(crate::ui::server_hub::tile(IconName::ScrollText, 48., c.warning, c.warning_soft))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .text_size(px(18.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(t(cx, "local-wizard-eula-title")),
                                    )
                                    .child(div().text_color(c.muted).child(t(cx, "local-wizard-eula-text"))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .p(px(14.))
                            .rounded(px(10.))
                            .bg(c.bg)
                            .border_1()
                            .border_color(c.border)
                            .child(icon(IconName::FileText, 16., c.muted))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-eula-name")))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(c.accent)
                                            .child(hermes_local_servers::eula::EULA_URL),
                                    ),
                            )
                            .child(activatable(
                                button(
                                    "local-eula-open",
                                    ButtonKind::Secondary,
                                    Some(IconName::ExternalLink),
                                    t(cx, "local-eula-open"),
                                    true,
                                    cx,
                                )
                                .border_1()
                                .border_color(c.border),
                                cx,
                                |_: &mut Self, _, cx| cx.open_url(hermes_local_servers::eula::EULA_URL),
                            )),
                    )
                    .child(check)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(c.border)
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(12.))
                                    .p(px(14.))
                                    .child(icon(IconName::CircleCheck, 16., c.success))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .child(t(cx, "local-eula-if-accept")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(c.muted)
                                                    .child(t(cx, "local-eula-if-accept-desc")),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(12.))
                                    .p(px(14.))
                                    .border_t_1()
                                    .border_color(c.border)
                                    .child(icon(IconName::CircleX, 16., c.muted))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div().font_weight(FontWeight::MEDIUM).child(t(cx, "local-eula-if-not")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(c.muted)
                                                    .child(t(cx, "local-eula-if-not-desc")),
                                            ),
                                    ),
                            ),
                    )
                    .child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "local-eula-old-note"))),
            )
            .into_any_element()
    }

    fn install_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let Some(id) = self.created.clone() else { return div().into_any_element() };
        let model = LocalServers::get(cx);
        let m = model.read(cx);
        let Some(vm) = m.server(&id).cloned() else { return div().into_any_element() };
        let inst = m.installs.get(&id).cloned().unwrap_or_default();
        let alive = m.state(&id).is_alive();
        let rt_rows: Vec<(String, String, String)> = m
            .runtime(&id)
            .map(|rt| {
                rt.log
                    .iter()
                    .rev()
                    .take(200)
                    .rev()
                    .filter_map(|r| match &r.entry {
                        LogEntry::Server(l) => {
                            Some((r.time.clone(), format!("{:?}", l.level).to_uppercase(), l.plain()))
                        }
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let progress = m.runtime(&id).and_then(|r| r.progress);
        let secs = |d: Option<std::time::Duration>| match d {
            Some(d) if d.as_millis() < 1000 => "<1 s".to_owned(),
            Some(d) => format!("{} s", d.as_secs()),
            None => String::new(),
        };
        let kind = vm.config.kind.display_name();
        let titles = [
            ta(
                cx,
                // Vanilla has no builds.
                if vm.config.kind == ServerKind::Vanilla {
                    "local-install-download-vanilla"
                } else {
                    "local-install-download"
                },
                crate::args![
                    ("kind", kind),
                    ("game", vm.config.game_version.clone()),
                    ("build", vm.config.build.clone().unwrap_or_default())
                ],
            ),
            t(cx, "local-install-java"),
            t(cx, "local-install-eula"),
            t(cx, "local-install-apply"),
            t(cx, "local-install-first-start"),
            t(cx, "local-install-ready"),
        ];
        let port = vm.config.port;
        let rows: Vec<AnyElement> = InstallStep::ALL
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let st = inst.steps[i];
                let glyph: AnyElement = match st {
                    StepState::Done => icon(IconName::CircleCheck, 16., c.success).into_any_element(),
                    StepState::Running => crate::ui::widgets::spinner(16., c.accent),
                    StepState::Failed => icon(IconName::CircleX, 16., c.danger).into_any_element(),
                    StepState::Skipped => icon(IconName::CircleMinus, 16., c.subtle).into_any_element(),
                    StepState::Pending => icon(IconName::CircleDashed, 16., c.subtle).into_any_element(),
                };
                let detail: SharedString = match (i, &inst.detail[i]) {
                    (_, Some(m)) => cx.global::<I18n>().message(m).into(),
                    (2, None) if st == StepState::Done => t(cx, "local-install-eula-done"),
                    (2, None) if st == StepState::Skipped => t(cx, "local-install-eula-skipped"),
                    (3, None) => ta(
                        cx,
                        "local-install-apply-desc",
                        crate::args![("port", port.to_string()), ("players", i64::from(vm.max_players.unwrap_or(20)))],
                    ),
                    (4, None) if st == StepState::Running => t(cx, "local-install-spawn"),
                    (5, None) => {
                        ta(cx, "local-install-address", crate::args![("address", format!("localhost:{port}"))])
                    }
                    _ => SharedString::default(),
                };
                let running = st == StepState::Running;
                let bar = (running && i == 4).then(|| progress.unwrap_or(0));
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(5.))
                    .when(i > 0, |d| d.border_t_1().border_color(c.border))
                    .when(running, |d| d.bg(c.surface2))
                    .child(glyph)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if st == StepState::Pending { c.muted } else { c.text })
                                    .child(titles[i].clone()),
                            )
                            .child(div().text_size(px(11.)).text_color(c.subtle).truncate().child(detail)),
                    )
                    .when_some(bar, |d, p| {
                        d.child(crate::ui::server_hub::meter(f32::from(p) / 100., 160., c.accent, &c).h(px(6.)))
                            .child(div().w(px(40.)).text_right().text_color(c.muted).child(format!("{p}%")))
                    })
                    .when(bar.is_none(), |d| {
                        d.child(div().text_size(px(12.)).text_color(c.muted).child(secs(inst.elapsed[i])))
                    })
                    .into_any_element()
            })
            .collect();
        let lan = lan_ip(Self::mock(cx)).map(|ip| format!("{ip}:{port}"));
        let copy_row = |label: SharedString, value: String, id: &'static str, cx: &mut Context<Self>| {
            let v2 = value.clone();
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(26.))
                .child(div().w(px(120.)).text_color(c.muted).text_size(px(12.)).child(label))
                .child(div().flex_1().text_size(px(12.)).child(value))
                .child(div().id(id).cursor_pointer().child(icon(IconName::Copy, 13., c.muted)).on_click(
                    cx.listener(move |_, _, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(v2.clone()))),
                ))
        };
        let mono = cx.global::<crate::theme::ActiveTheme>().fonts.mono.clone();
        let output = div()
            .id("local-install-output")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(px(12.))
            .rounded(px(10.))
            .bg(c.rail)
            .border_1()
            .border_color(c.border)
            .overflow_y_scroll()
            .font_family(mono)
            .text_size(px(11.))
            .children(rt_rows.into_iter().map(|(time, level, text)| {
                div()
                    .flex()
                    .gap(px(12.))
                    .child(div().w(px(56.)).flex_none().text_color(c.subtle).child(time))
                    .child(
                        div()
                            .w(px(40.))
                            .flex_none()
                            .text_color(c.subtle)
                            .text_size(px(10.))
                            .font_weight(FontWeight::BOLD)
                            .child(level),
                    )
                    .child(div().flex_1().min_w_0().child(text))
            }));
        let done = inst.done_count();
        let error = inst.error.clone().map(|e| cx.global::<I18n>().message(&e));
        let tech = inst.technical.clone();
        let left = div()
            .id("local-install-steps")
            .flex()
            .flex_col()
            .gap(px(10.))
            .w(px(520.))
            .flex_none()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(ta(
                        cx,
                        "local-install-title",
                        crate::args![("name", vm.config.name.clone())],
                    )))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(ta(
                        cx,
                        "local-install-count",
                        crate::args![("done", done as i64), ("total", 6_i64)],
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(c.border)
                    .overflow_hidden()
                    .children(rows),
            )
            .when_some(error, |d, e| {
                d.child(crate::ui::kit::banner(crate::ui::kit::Tone::Danger, e.into(), None, &c))
                    .when_some(tech, |d, t| d.child(div().text_size(px(11.)).text_color(c.subtle).child(t)))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(c.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(IconName::Users, 14., c.muted))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-friends-title"))),
                    )
                    .child(copy_row(
                        t(cx, "local-friends-this-pc"),
                        format!("localhost:{port}"),
                        "local-copy-local",
                        cx,
                    ))
                    .when_some(lan, |d, lan| d.child(copy_row(t(cx, "local-friends-lan"), lan, "local-copy-lan", cx)))
                    .child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-friends-internet")))
                    .when(cfg!(windows), |d| {
                        // AppContainer loopback isolation (`hermes_sandbox::loopback_exempt_for`).
                        d.child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-friends-sandbox")))
                    }),
            );
        let right = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-install-output")))
                    .when(alive, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_color(c.success)
                                .text_size(px(12.))
                                .child(crate::ui::server_hub::dot(c.success))
                                .child(t(cx, "local-live")),
                        )
                    }),
            )
            .child(output);
        div().flex().gap(px(20.)).p(px(20.)).h(px(470.)).child(left).child(right).into_any_element()
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let c = colors(cx);
        let can = self.can_next(cx);
        let next_label = match self.step {
            Step::Type if self.card() == TypeCard::Import => t(cx, "local-import-choose"),
            Step::Basics if self.eula_needed != Some(true) => t(cx, "local-wizard-create"),
            Step::Eula => t(cx, "local-wizard-create"),
            _ => t(cx, "local-wizard-next"),
        };
        let left: AnyElement = match self.step {
            Step::Type => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(c.muted)
                .child(icon(IconName::Info, 14., c.muted))
                .child(t(cx, "local-wizard-type-hint"))
                .into_any_element(),
            Step::Version => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(c.muted)
                .child(icon(IconName::Info, 14., c.muted))
                .child(ta(
                    cx,
                    "local-wizard-version-hint",
                    crate::args![("game", self.version.clone().unwrap_or_default())],
                ))
                .into_any_element(),
            Step::Install => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(c.muted)
                .child(icon(IconName::Info, 14., c.muted))
                .child(t(cx, "local-wizard-install-hint"))
                .into_any_element(),
            _ => {
                let kind = self.kind().map(|k| k.display_name()).unwrap_or_default();
                let mut s = format!("{kind} {}", self.version.clone().unwrap_or_default());
                if self.step == Step::Eula {
                    s = format!(
                        "{} · {s} · {} · {} GB",
                        self.name.read(cx).value(),
                        self.port.read(cx).value(),
                        self.memory_mb / 1024
                    );
                } else if let Some(b) = &self.build {
                    s.push_str(&format!(" · build #{b}"));
                }
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(super::icon::key_art(&self.icon, 20., 5., cx))
                    .child(s)
                    .into_any_element()
            }
        };
        let mut right = div().flex().items_center().gap(px(10.));
        match self.step {
            Step::Install => {
                let id = self.created.clone();
                let finished = id.as_ref().is_some_and(|id| {
                    LocalServers::get(cx).read(cx).installs.get(id).is_some_and(|i| i.finished || i.error.is_some())
                });
                if !finished {
                    right = right.child(activatable(
                        button(
                            "local-install-cancel",
                            ButtonKind::Ghost,
                            None,
                            t(cx, "local-install-cancel"),
                            true,
                            cx,
                        ),
                        cx,
                        move |this: &mut Self, _, cx| {
                            if let Some(id) = id.clone() {
                                LocalServers::get(cx).update(cx, |m, cx| m.cancel_install(&id, cx));
                            }
                            this.close(cx);
                        },
                    ));
                }
                right = right.child(activatable(
                    button(
                        "local-install-background",
                        if finished { ButtonKind::Primary } else { ButtonKind::Secondary },
                        Some(if finished { IconName::SquareTerminal } else { IconName::Minimize2 }),
                        if finished { t(cx, "local-install-open") } else { t(cx, "local-install-background") },
                        true,
                        cx,
                    ),
                    cx,
                    |this: &mut Self, _, cx| this.close(cx),
                ));
            }
            _ => {
                if self.step == Step::Type {
                    right = right.child(activatable(
                        button("local-wizard-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), true, cx),
                        cx,
                        |this: &mut Self, _, cx| this.close(cx),
                    ));
                } else {
                    right = right.child(activatable(
                        button(
                            "local-wizard-back",
                            ButtonKind::Ghost,
                            Some(IconName::ArrowLeft),
                            t(cx, "local-wizard-back"),
                            true,
                            cx,
                        ),
                        cx,
                        |this: &mut Self, _, cx| this.back(cx),
                    ));
                }
                if self.step == Step::Eula && !can {
                    right = right.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(c.subtle)
                            .child(icon(IconName::Lock, 12., c.subtle))
                            .child(t(cx, "local-eula-to-create")),
                    );
                }
                let glyph = if matches!(self.step, Step::Eula)
                    || (self.step == Step::Basics && self.eula_needed != Some(true))
                {
                    IconName::Check
                } else {
                    IconName::ArrowRight
                };
                let el = button("local-wizard-next", ButtonKind::Primary, None, next_label, !can, cx)
                    .child(keycap("Enter", &c))
                    .child(icon(glyph, 15., c.accent_fg));
                right = right.child(if can {
                    activatable(el, cx, |this: &mut Self, w, cx| this.next(w, cx)).into_any_element()
                } else {
                    el.opacity(0.5).into_any_element()
                });
            }
        }
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(20.))
            .py(px(14.))
            .border_t_1()
            .border_color(c.border)
            .child(div().flex_1().min_w_0().child(left))
            .child(right)
    }
}

impl Render for Wizard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        let body = match self.step {
            Step::Type => self.type_step(cx),
            Step::Version => self.version_step(cx),
            Step::Basics => self.basics_step(cx),
            Step::Eula => self.eula_step(cx),
            Step::Install => self.install_step(cx),
        };
        let error = self.error.clone();
        let content = div()
            .flex()
            .flex_col()
            .child(self.header(cx))
            .child(self.stepper_bar(cx))
            .child(div().min_h(px(470.)).child(body))
            .when_some(error, |d, e| {
                d.child(div().px(px(20.)).pb(px(10.)).child(crate::ui::kit::banner(
                    crate::ui::kit::Tone::Danger,
                    e,
                    None,
                    &c,
                )))
            })
            .child(self.footer(cx));
        div()
            .id("local-wizard-scrim")
            .absolute()
            .inset_0()
            .bg(c.overlay)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("local-wizard")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, w, cx| this.on_key(ev, w, cx)))
                    .occlude()
                    .w(px(980.))
                    .max_w_full()
                    .max_h_full()
                    .rounded(px(14.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border_strong)
                    .overflow_hidden()
                    .child(content),
            )
    }
}
