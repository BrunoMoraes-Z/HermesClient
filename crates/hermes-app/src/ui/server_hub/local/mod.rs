//! Local servers in the Server Hub (prototype frames 36–64): the server page shell (header,
//! power buttons, tabs) and the tab contents.
//!
//! The shared model lives in [`crate::services::server_hub::local`] ([`LocalServers`]); every tab
//! receives a [`LocalServerHandle`]: the server id plus the model, with helpers to read the
//! config, the folder and the running state, to send console commands and to save changes.
//!
//! Tab contents:
//! - Console and Settings: [`page`] (this module's siblings `page.rs`, `console.rs`,
//!   `settings.rs`);
//! - Properties (with the MOTD editor), Worlds (with data packs and "Create world"),
//!   Plugins/Mods and Files: standalone components (`properties.rs`, `motd.rs`, `worlds.rs`,
//!   `plugins.rs`, `files.rs`). Until they exist, the `render_*` functions below draw a
//!   placeholder; replace each body with the real component (keep the signatures, the page shell
//!   calls them).
//!
//! A tab component that needs its own state can keep it in a GPUI entity stored with
//! `app.screen::<T>(cx, ...)` (one per screen type) keyed by [`LocalServerHandle::id`], and
//! should observe [`LocalServerHandle::model`] (or compare [`LocalServerHandle::revision`]) to
//! reload when the server's files change (rename, install, start/stop, icon).

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::{AnyElement, App, AppContext as _, Context, Entity, IntoElement, Window, div};
use hermes_core::InstanceId;
use hermes_local_servers::{ContentSupport, ServerConfig, ServerKind, ServerRepo};

use crate::app::{HermesApp, Route};
use crate::services::server_hub::local::{LocalServers, RunState};
use crate::ui::server_hub::{Dialog, HubRoute, HubUi};

pub mod console;
pub mod create;
pub mod deps;
pub mod files;
pub mod home;
pub mod icon;
pub mod motd;
pub mod page;
pub mod plugins;
pub mod properties;
pub mod settings;
pub mod worlds;

/// Tabs of a local server page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalTab {
    Console,
    /// `server.properties` (with the MOTD editor).
    Properties,
    /// Worlds, data packs, "Create world".
    Worlds,
    /// Plugins and/or mods (label from [`ContentSupport`]); hidden on Vanilla.
    Content,
    Files,
    Settings,
}

impl LocalTab {
    pub const ALL: [LocalTab; 6] = [
        LocalTab::Console,
        LocalTab::Properties,
        LocalTab::Worlds,
        LocalTab::Content,
        LocalTab::Files,
        LocalTab::Settings,
    ];

    /// Fluent id of the tab label (`Content` depends on what the server loads: see
    /// [`content_label_id`]).
    pub fn label_id(self, content: ContentSupport) -> &'static str {
        match self {
            LocalTab::Console => "hub-tab-console",
            LocalTab::Properties => "local-tab-properties",
            LocalTab::Worlds => "local-tab-worlds",
            LocalTab::Content => content_label_id(content),
            LocalTab::Files => "hub-tab-files",
            LocalTab::Settings => "hub-tab-settings",
        }
    }

    pub fn icon(self, content: ContentSupport) -> IconName {
        match self {
            LocalTab::Console => IconName::SquareTerminal,
            LocalTab::Properties => IconName::SlidersHorizontal,
            LocalTab::Worlds => IconName::Globe,
            LocalTab::Content if !content.plugins => IconName::Package,
            LocalTab::Content => IconName::Puzzle,
            LocalTab::Files => IconName::Folder,
            LocalTab::Settings => IconName::Settings,
        }
    }

    /// Whether the tab exists for this server (no Plugins/Mods tab on Vanilla).
    pub fn available(self, content: ContentSupport) -> bool {
        self != LocalTab::Content || content.plugins || content.mods
    }

    /// Route segment (`HERMES_START_ROUTE=hub/local/<id>/<tab>`).
    pub fn slug(self) -> &'static str {
        match self {
            LocalTab::Console => "console",
            LocalTab::Properties => "properties",
            LocalTab::Worlds => "worlds",
            LocalTab::Content => "content",
            LocalTab::Files => "files",
            LocalTab::Settings => "settings",
        }
    }

    pub fn parse(s: &str) -> Self {
        LocalTab::ALL.into_iter().find(|t| t.slug().eq_ignore_ascii_case(s)).unwrap_or(LocalTab::Console)
    }
}

/// "Plugins", "Mods" or "Plugins & mods".
pub fn content_label_id(content: ContentSupport) -> &'static str {
    match (content.plugins, content.mods) {
        (true, true) => "local-tab-plugins-mods",
        (false, true) => "local-tab-mods",
        _ => "local-tab-plugins",
    }
}

/// What a tab component gets: one local server of the shared model. Cheap to clone.
#[derive(Clone)]
pub struct LocalServerHandle {
    pub id: InstanceId,
    pub model: Entity<LocalServers>,
}

impl LocalServerHandle {
    pub fn new(id: InstanceId, cx: &mut App) -> Self {
        Self { id, model: LocalServers::get(cx) }
    }

    /// `hermes-server.toml` as last loaded (`None` once the server was deleted).
    pub fn config(&self, cx: &App) -> Option<ServerConfig> {
        self.model.read(cx).server(&self.id).map(|s| s.config.clone())
    }

    pub fn name(&self, cx: &App) -> String {
        self.model.read(cx).server(&self.id).map(|s| s.config.name.clone()).unwrap_or_default()
    }

    pub fn kind(&self, cx: &App) -> Option<ServerKind> {
        self.model.read(cx).server(&self.id).map(|s| s.config.kind)
    }

    /// Minecraft version id (`1.21.4`).
    pub fn game_version(&self, cx: &App) -> String {
        self.model.read(cx).server(&self.id).map(|s| s.config.game_version.clone()).unwrap_or_default()
    }

    /// The server folder (`<data>/servers/<id>/`; a scratch folder in mock mode).
    pub fn dir(&self, cx: &App) -> PathBuf {
        self.model.read(cx).dir(&self.id)
    }

    /// The repository (`server.properties`, EULA, rename...). Blocking calls: run them with
    /// [`crate::rt::spawn_blocking`].
    pub fn repo(&self, cx: &App) -> ServerRepo {
        self.model.read(cx).repo()
    }

    /// Launcher trash (deleting worlds, plugins...).
    pub fn trash(&self, cx: &App) -> hermes_instance::Trash {
        hermes_instance::Trash::for_data(&crate::services::Services::get(cx).dirs)
    }

    pub fn state(&self, cx: &App) -> RunState {
        self.model.read(cx).state(&self.id)
    }

    /// The process is alive (starting, running or stopping): file changes that need a stopped
    /// server must be refused or deferred.
    pub fn is_running(&self, cx: &App) -> bool {
        self.state(cx).is_alive()
    }

    /// Mock mode (`--mock`): nothing runs; actions should only update the view.
    pub fn mock(&self, cx: &App) -> bool {
        self.model.read(cx).mock
    }

    /// Bumped whenever the server changes on disk through Hermes (config, icon, install,
    /// start/stop, a tab saving files): compare it to reload cached data.
    pub fn revision(&self, cx: &App) -> u64 {
        self.model.read(cx).server(&self.id).map(|s| s.revision).unwrap_or(0)
    }

    /// Sends a console command to the running server (echoed in the Console tab). Ignored when
    /// the server is not running.
    pub fn send_command(&self, command: &str, cx: &mut App) {
        let id = self.id.clone();
        let command = command.to_owned();
        self.model.update(cx, |m, cx| m.send_command(&id, &command, cx));
    }

    /// Re-reads `hermes-server.toml` and bumps [`LocalServerHandle::revision`] (call it after a
    /// tab changed the server's files, e.g. `server-port` in `server.properties`).
    pub fn changed(&self, cx: &mut App) {
        let id = self.id.clone();
        self.model.update(cx, |m, cx| m.reload_one(&id, cx));
    }
}

// ---------------------------------------------------------------------------
// Tab contents owned by the standalone components.

/// Properties tab (frames 45–46), MOTD editor included (frame 47).
pub fn render_properties(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    properties::render(app, server, window, cx)
}

/// The MOTD editor (frame 47), drawn over the Properties tab while it is open. `None` when it is
/// closed.
pub fn render_motd(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> Option<AnyElement> {
    motd::render(app, server, window, cx)
}

/// Worlds tab (frames 48–50, 61–64): worlds, data packs, "Create world".
pub fn render_worlds(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    worlds::render(app, server, window, cx)
}

/// Plugins / Mods tab (frames 51–53).
pub fn render_plugins(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    plugins::render(app, server, window, cx)
}

/// Files tab (frame 54).
pub fn render_files(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    files::render(app, server, window, cx)
}

/// Badge count of a tab label (worlds, plugins/mods), when the component knows it. `None` hides
/// the badge.
pub fn tab_count(server: &LocalServerHandle, tab: LocalTab, cx: &App) -> Option<usize> {
    worlds::TabCounts::get(server, tab, cx)
}

// ---------------------------------------------------------------------------
// Dialogs

/// Who receives the icon picked in [`LocalDialog::Icon`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IconTarget {
    /// An existing server (`id`).
    Server(String),
    /// The create wizard (frame 41).
    Wizard,
}

/// Power actions that ask first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalPower {
    Stop,
    Restart,
    Kill,
}

/// Dialogs of the local servers (drawn by [`render_dialog`]).
#[derive(Debug, Clone, PartialEq)]
pub enum LocalDialog {
    /// "New local server" wizard (frames 39–43).
    Create,
    /// Icon picker (frames 37–38).
    Icon(IconTarget),
    Power(String, LocalPower),
    /// Delete with the name typed (frame 56).
    Delete(String),
}

pub fn render_dialog(
    app: &mut HermesApp,
    st: &Entity<HubUi>,
    d: LocalDialog,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    match d {
        LocalDialog::Create => match st.read(cx).local.wizard.clone() {
            Some(w) => w.into_any_element(),
            None => div().into_any_element(),
        },
        LocalDialog::Icon(_) => match st.read(cx).local.icon.clone() {
            Some(p) => p.into_any_element(),
            None => div().into_any_element(),
        },
        LocalDialog::Power(id, power) => page::power_dialog(app, &id, power, cx),
        LocalDialog::Delete(id) => settings::delete_dialog(app, &id, window, cx),
    }
}

/// Opens a local dialog.
pub fn ask(app: &mut HermesApp, d: LocalDialog, window: &mut Window, cx: &mut Context<HermesApp>) {
    let st = super::ui(app, window, cx);
    st.update(cx, |s, cx| {
        s.dialog = Some(Dialog::Local(d));
        s.option = false;
        cx.notify();
    });
}

/// "New local server": opens the wizard (`import` starts on the "Import folder" card).
pub fn open_wizard(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) {
    if !crate::services::server_hub::enabled(cx) {
        return;
    }
    let st = super::ui(app, window, cx);
    let wizard = cx.new(|cx| create::Wizard::new(window, cx));
    let obs = cx.observe(&wizard, |_, _, cx| cx.notify());
    st.update(cx, |s, cx| {
        s.local.wizard = Some(wizard);
        s.local.subs = vec![obs];
        s.dialog = Some(Dialog::Local(LocalDialog::Create));
        cx.notify();
    });
}

/// Opens the icon picker for a server or for the wizard.
pub fn open_icon_picker(app: &mut HermesApp, target: IconTarget, window: &mut Window, cx: &mut Context<HermesApp>) {
    let st = super::ui(app, window, cx);
    let picker = cx.new(|cx| icon::ServerIconPicker::new(target.clone(), window, cx));
    let obs = cx.observe(&picker, |_, _, cx| cx.notify());
    st.update(cx, |s, cx| {
        s.local.icon = Some(picker);
        s.local.icon_sub = Some(obs);
        s.dialog = Some(Dialog::Local(LocalDialog::Icon(target)));
        cx.notify();
    });
}

/// Closes the open local dialog (the icon picker of the wizard goes back to the wizard).
pub fn close_dialog(app: &mut HermesApp, cx: &mut Context<HermesApp>) {
    let Some(st) = super::hub_ui(app, cx) else { return };
    st.update(cx, |s, cx| {
        s.dialog = match &s.dialog {
            Some(Dialog::Local(LocalDialog::Icon(IconTarget::Wizard))) => Some(Dialog::Local(LocalDialog::Create)),
            _ => None,
        };
        if !matches!(s.dialog, Some(Dialog::Local(LocalDialog::Create))) {
            s.local.wizard = None;
        }
        s.local.icon = None;
        s.option = false;
        cx.notify();
    });
}

/// Route of a server's page.
pub fn route(id: &str, tab: LocalTab) -> Route {
    Route::ServerHub(HubRoute::Local { id: id.to_owned(), tab })
}

/// Mock mode: `HERMES_MOCK_HUB_DIALOG=local-create[-version|-basics|-eula|-install]|local-icon|
/// local-delete|local-kill` opens a local dialog at startup (frames 37, 39–43, 56).
pub fn mock_dialog(
    app: &mut HermesApp,
    which: &str,
    route: &HubRoute,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) {
    let server = match route {
        HubRoute::Local { id, .. } => id.clone(),
        _ => "survival-familia".to_owned(),
    };
    match which {
        "local-icon" => open_icon_picker(app, IconTarget::Server(server), window, cx),
        "local-delete" => ask(app, LocalDialog::Delete(server), window, cx),
        "local-kill" => ask(app, LocalDialog::Power(server, LocalPower::Kill), window, cx),
        w if w.starts_with("local-create") => {
            open_wizard(app, window, cx);
            let step = match w {
                "local-create-version" => 1,
                "local-create-basics" => 2,
                "local-create-eula" => 3,
                "local-create-install" => 4,
                _ => 0,
            };
            if let Some(wz) = super::hub_ui(app, cx).and_then(|s| s.read(cx).local.wizard.clone()) {
                wz.update(cx, |w, cx| w.mock_step(step, window, cx));
            }
        }
        _ => {}
    }
}
