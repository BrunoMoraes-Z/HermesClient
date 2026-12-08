//! Server Hub (opt-in, `[features] server_hub`): saved RCON / Pterodactyl-Pelican connections,
//! their status for the Hub home, and the plumbing the consoles share (secrets, panel clients,
//! error mapping).
//!
//! Nothing here runs while the feature is off: the [`HubModel`] is created lazily the first time
//! the Hub is shown, and [`set_enabled`]`(false)` drops every client, task and session.
//! Secrets only go through [`hermes_servers::ConnectionStore`] (encrypted vault); they are never
//! logged or kept in view state longer than a request needs them.

#![allow(clippy::result_large_err)]

pub mod local;
pub mod local_logic;
mod local_mock;
pub mod logic;
pub mod mock;
pub mod prefs;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use hermes_core::{Localize, Message, SecretString};
use hermes_servers::panel::{PanelFlavor, PowerState, ResourceUsage, Server};
use hermes_servers::rcon::RconOperation;
use hermes_servers::{
    ConnectionDraft, ConnectionError, ConnectionId, ConnectionStore, ConnectionTarget, NetworkScope, PanelClient,
    PanelConfig, PanelError, RconClient, RconError, SavedConnection,
};
use hermes_store::SecretStore;

use crate::services::Services;
use crate::settings::AppSettings;
pub use prefs::HubPrefs;

pub type Secrets = Arc<dyn SecretStore>;
pub type Store = ConnectionStore<Secrets>;

/// Interval of the optional background refresh (Settings → Experimental features).
pub const BACKGROUND_REFRESH: Duration = Duration::from_secs(60);

/// Whether the Server Hub is enabled in `config.toml`.
pub fn enabled(cx: &App) -> bool {
    cx.global::<AppSettings>().config.features.server_hub
}

/// Turns the feature on or off (persisted). Turning it off closes every connection.
pub fn set_enabled(on: bool, cx: &mut App) {
    cx.global_mut::<AppSettings>().config.features.server_hub = on;
    AppSettings::save(cx);
    crate::services::shortcuts::refresh_bindings(cx);
    if !on && let Some(hub) = HubModel::existing(cx) {
        hub.update(cx, |h, cx| h.shutdown(cx));
    }
    cx.refresh_windows();
}

// ---------------------------------------------------------------------------
// Errors

/// What kind of failure, for the actionable error screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailKind {
    /// Nothing answered in time (firewall, RCON disabled, wrong port).
    Timeout,
    /// The port is closed (RCON disabled or wrong port).
    Refused,
    /// DNS / route failure.
    Unreachable,
    /// Wrong password, revoked or invalid API key.
    Auth,
    /// The vault has no secret for the connection.
    MissingSecret,
    Other,
}

/// A failure ready for the UI: localized message plus English technical detail (no secrets).
#[derive(Debug, Clone, PartialEq)]
pub struct HubError {
    pub kind: FailKind,
    pub message: Message,
    pub technical: String,
}

impl HubError {
    pub fn missing_secret() -> Self {
        Self {
            kind: FailKind::MissingSecret,
            message: Message::new("hub-error-missing-secret"),
            technical: "no secret in the vault".into(),
        }
    }

    pub fn internal(detail: impl std::fmt::Display) -> Self {
        Self { kind: FailKind::Other, message: Message::new("error-internal"), technical: detail.to_string() }
    }
}

impl From<&RconError> for HubError {
    fn from(e: &RconError) -> Self {
        let kind = match e {
            RconError::Timeout(RconOperation::Connect | RconOperation::Login) => FailKind::Timeout,
            RconError::Timeout(_) => FailKind::Other,
            RconError::ConnectionRefused { .. } => FailKind::Refused,
            RconError::Unreachable { .. } | RconError::InvalidAddress { .. } => FailKind::Unreachable,
            RconError::AuthFailed => FailKind::Auth,
            _ => FailKind::Other,
        };
        Self { kind, message: e.message(), technical: e.to_string() }
    }
}

impl From<&PanelError> for HubError {
    fn from(e: &PanelError) -> Self {
        let kind = match e {
            PanelError::Timeout => FailKind::Timeout,
            PanelError::Connect { .. } => FailKind::Unreachable,
            PanelError::Unauthorized
            | PanelError::Forbidden
            | PanelError::InvalidApiKey
            | PanelError::ApplicationApiKey
            | PanelError::ConsoleAuth => FailKind::Auth,
            _ => FailKind::Other,
        };
        Self { kind, message: e.message(), technical: e.to_string() }
    }
}

impl From<&ConnectionError> for HubError {
    fn from(e: &ConnectionError) -> Self {
        match e {
            ConnectionError::Panel(p) => p.into(),
            _ => Self { kind: FailKind::Other, message: e.message(), technical: e.to_string() },
        }
    }
}

/// Error of a job (tasks panel) from a hub error.
pub fn job_error(e: &HubError) -> hermes_core::jobs::UserFacingError {
    crate::services::user_error_from(Message::new("error-title-generic"), e.message.clone(), e.technical.clone())
}

// ---------------------------------------------------------------------------
// View models

/// Result of the last check of a connection (Hub home).
#[derive(Debug, Clone, PartialEq)]
pub enum Probe {
    /// Not checked in this session (RCON on a public address waits for the user's confirmation).
    Unknown,
    Checking,
    Online {
        latency_ms: u64,
    },
    Failed(HubError),
}

/// Players/version from a server list ping of a panel server's main address.
#[derive(Debug, Clone, PartialEq)]
pub struct PingInfo {
    pub players: (i64, i64),
    pub version: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PanelServerVm {
    pub server: Server,
    pub usage: Option<ResourceUsage>,
    pub ping: Option<PingInfo>,
}

impl PanelServerVm {
    pub fn state(&self) -> PowerState {
        self.usage.as_ref().map(|u| u.current_state).unwrap_or(PowerState::Unknown)
    }

    /// `host:port` players connect to (alias when the panel has one).
    pub fn address(&self) -> Option<String> {
        self.server.default_allocation().map(|a| {
            let host = a.ip_alias.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| a.ip.clone());
            format!("{host}:{}", a.port)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum PanelState {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed(HubError),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PanelVm {
    pub state: PanelState,
    /// Username of the API key's account.
    pub account: Option<String>,
    pub servers: Vec<PanelServerVm>,
}

/// Result of "Test connection" in the add/edit dialog.
#[derive(Debug, Clone, PartialEq)]
pub enum TestResult {
    Rcon { latency_ms: u64, scope: NetworkScope },
    Panel { account: String, servers: Vec<Server> },
}

// ---------------------------------------------------------------------------
// Model

pub struct HubModel {
    pub mock: bool,
    pub loaded: bool,
    /// `connections.toml` was written by a newer Hermes (read-only).
    pub read_only: bool,
    pub load_error: Option<HubError>,
    pub connections: Vec<SavedConnection>,
    pub rcon: HashMap<ConnectionId, Probe>,
    pub panels: HashMap<ConnectionId, PanelVm>,
    pub prefs: HubPrefs,
    /// Number of secrets stored for the connections (Settings → Experimental features).
    pub secret_count: usize,
    prefs_path: Option<PathBuf>,
    store: Option<Arc<Store>>,
    vault: Option<Secrets>,
    clients: HashMap<ConnectionId, PanelClient>,
    tasks: HashMap<String, Task<()>>,
    refresh_timer: Option<Task<()>>,
    /// Last time the Hub home was drawn (the background refresh only runs while it is visible).
    pub last_seen: Option<Instant>,
    /// Bumped by [`HubModel::shutdown`]: results of older requests are dropped.
    epoch: u64,
    /// `server-icon.png` of panel servers (read-only, never uploaded), keyed by
    /// `(connection, identifier)`; fetched once per session and cached on disk.
    pub icons: HashMap<(ConnectionId, String), Arc<gpui_kit::Image>>,
    icons_tried: std::collections::HashSet<(ConnectionId, String)>,
    /// The Hub home asked for the first status check (done once the list is loaded).
    check_requested: bool,
    checked: bool,
    store_ready: bool,
}

struct HubGlobal(Entity<HubModel>);

impl Global for HubGlobal {}

impl HubModel {
    /// The model, created on first use (only when the Hub is shown).
    pub fn get(cx: &mut App) -> Entity<HubModel> {
        if let Some(h) = cx.try_global::<HubGlobal>() {
            return h.0.clone();
        }
        let mock = Services::get(cx).mock;
        let entity = cx.new(|_| HubModel::new(mock));
        cx.set_global(HubGlobal(entity.clone()));
        entity
    }

    pub fn existing(cx: &App) -> Option<Entity<HubModel>> {
        cx.try_global::<HubGlobal>().map(|h| h.0.clone())
    }

    fn new(mock: bool) -> Self {
        Self {
            mock,
            loaded: false,
            read_only: false,
            load_error: None,
            connections: Vec::new(),
            rcon: HashMap::new(),
            panels: HashMap::new(),
            prefs: HubPrefs::default(),
            secret_count: 0,
            prefs_path: None,
            store: None,
            vault: None,
            clients: HashMap::new(),
            tasks: HashMap::new(),
            refresh_timer: None,
            last_seen: None,
            epoch: 0,
            icons: HashMap::new(),
            icons_tried: std::collections::HashSet::new(),
            check_requested: false,
            checked: false,
            store_ready: false,
        }
    }

    pub fn connection(&self, id: ConnectionId) -> Option<&SavedConnection> {
        self.connections.iter().find(|c| c.id == id)
    }

    /// Loads the saved connections and preferences (once), then checks them.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        if self.mock {
            mock::populate(self);
            self.start_refresh_timer(cx);
            cx.notify();
            return;
        }
        let services = Services::get(cx);
        let dirs = services.dirs.clone();
        let vault: Secrets = crate::services::tokens::shared_vault(&dirs, services.custom_root);
        self.vault = Some(vault.clone());
        let path = Store::default_path(&dirs);
        let prefs_path = HubPrefs::path(&dirs);
        self.prefs_path = Some(prefs_path.clone());
        let epoch = self.epoch;
        let task = crate::rt::spawn_blocking(cx, move || {
            let prefs = HubPrefs::load(&prefs_path);
            let store = ConnectionStore::open(path, vault.clone());
            let count = store.as_ref().map(|s| count_secrets(s, &vault)).unwrap_or(0);
            (prefs, store, count)
        });
        self.tasks.insert(
            "load".into(),
            cx.spawn(async move |this, cx| {
                let Ok((prefs, store, count)) = task.await else { return };
                let _ = this.update(cx, |h, cx| {
                    if h.epoch != epoch {
                        return;
                    }
                    h.prefs = prefs;
                    h.secret_count = count;
                    match store {
                        Ok(s) => {
                            h.read_only = s.is_read_only();
                            h.connections = s.list();
                            h.store = Some(Arc::new(s));
                        }
                        Err(e) => {
                            tracing::warn!("could not open the server hub connections: {e}");
                            h.load_error = Some((&e).into());
                        }
                    }
                    h.store_ready = true;
                    if h.check_requested && !h.checked {
                        h.checked = true;
                        h.refresh_all(cx);
                    }
                    h.start_refresh_timer(cx);
                    cx.notify();
                });
            }),
        );
    }

    /// First status check of every connection, once per session (the Hub home calls it; the
    /// settings page only loads the list).
    pub fn ensure_checked(&mut self, cx: &mut Context<Self>) {
        self.check_requested = true;
        if self.store_ready && !self.checked {
            self.checked = true;
            self.refresh_all(cx);
        }
    }

    /// Closes everything (feature turned off): clients, checks, timers. The saved connections
    /// stay on disk; the next [`HubModel::ensure_loaded`] reloads them.
    pub fn shutdown(&mut self, cx: &mut Context<Self>) {
        self.epoch += 1;
        self.tasks.clear();
        self.refresh_timer = None;
        self.clients.clear();
        self.rcon.clear();
        self.panels.clear();
        self.connections.clear();
        self.store = None;
        self.loaded = false;
        self.store_ready = false;
        self.checked = false;
        self.check_requested = false;
        cx.notify();
    }

    fn save_prefs(&self) {
        if let Some(p) = &self.prefs_path {
            self.prefs.save(p);
        }
    }

    /// Changes the preferences and saves them.
    pub fn update_prefs(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut HubPrefs)) {
        f(&mut self.prefs);
        self.save_prefs();
        cx.notify();
    }

    /// Records that a console of `id` was opened now.
    pub fn touch(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        self.update_prefs(cx, |p| {
            p.last_used.insert(id.to_string(), now);
        });
    }

    /// Whether the user already accepted RCON in clear text to this connection's address.
    pub fn public_rcon_accepted(&self, conn: &SavedConnection) -> bool {
        match &conn.target {
            ConnectionTarget::Rcon { host, port } => {
                self.prefs.accepted_public_rcon.contains(&logic::acceptance_key(&conn.id.to_string(), host, *port))
            }
            ConnectionTarget::Panel { .. } => true,
        }
    }

    pub fn accept_public_rcon(&mut self, conn: &SavedConnection, cx: &mut Context<Self>) {
        if let ConnectionTarget::Rcon { host, port } = &conn.target {
            let key = logic::acceptance_key(&conn.id.to_string(), host, *port);
            self.update_prefs(cx, |p| {
                p.accepted_public_rcon.insert(key);
            });
        }
    }

    // -----------------------------------------------------------------------
    // Secrets and clients

    /// The connection's secret, read off the UI thread.
    pub fn secret(&self, id: ConnectionId, cx: &App) -> Task<Result<SecretString, HubError>> {
        if self.mock {
            return Task::ready(Ok(SecretString::new("mock-secret")));
        }
        let Some(store) = self.store.clone() else {
            return Task::ready(Err(HubError::missing_secret()));
        };
        let task = crate::rt::spawn_blocking(cx, move || store.secret(id));
        cx.background_executor().spawn(async move {
            match task.await {
                Ok(Ok(Some(s))) => Ok(s),
                Ok(Ok(None)) => Err(HubError::missing_secret()),
                Ok(Err(e)) => Err((&e).into()),
                Err(e) => Err(HubError::internal(e)),
            }
        })
    }

    /// Panel client of a connection (cached; built from the vault's API key).
    pub fn panel_client(&mut self, id: ConnectionId, cx: &mut Context<Self>) -> Task<Result<PanelClient, HubError>> {
        if let Some(c) = self.clients.get(&id) {
            return Task::ready(Ok(c.clone()));
        }
        let Some(conn) = self.connection(id).cloned() else {
            return Task::ready(Err(HubError::internal("unknown connection")));
        };
        let ConnectionTarget::Panel { url, allow_insecure_localhost, .. } = conn.target else {
            return Task::ready(Err(HubError::internal("not a panel connection")));
        };
        let http = Services::get(cx).http.clone();
        let secret = self.secret(id, cx);
        cx.spawn(async move |this, cx| {
            let key = secret.await?;
            let cfg = PanelConfig { allow_insecure_localhost, ..PanelConfig::default() };
            let client = PanelClient::new(http, &url, key, cfg).map_err(|e| HubError::from(&e))?;
            let _ = this.update(cx, |h, _| {
                h.clients.insert(id, client.clone());
            });
            Ok(client)
        })
    }

    // -----------------------------------------------------------------------
    // Status of the Hub home

    /// Checks every connection: panels list their servers; RCON logs in and out, except on public
    /// addresses not accepted yet (no password is sent before the user confirms).
    pub fn refresh_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<ConnectionId> = self.connections.iter().map(|c| c.id).collect();
        for id in ids {
            self.refresh(id, cx);
        }
    }

    pub fn refresh(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        let Some(conn) = self.connection(id).cloned() else { return };
        match conn.target {
            ConnectionTarget::Rcon { .. } => self.probe_rcon(&conn, cx),
            ConnectionTarget::Panel { .. } => self.refresh_panel(id, cx),
        }
    }

    fn probe_rcon(&mut self, conn: &SavedConnection, cx: &mut Context<Self>) {
        let Some(cfg) = conn.target.rcon_config() else { return };
        let id = conn.id;
        if self.mock {
            return;
        }
        if logic::rcon_needs_confirmation(cfg.network_scope(), self.public_rcon_accepted(conn)) {
            // Host names are classified once resolved; until then only accepted ones are probed.
            self.rcon.insert(id, Probe::Unknown);
            cx.notify();
            return;
        }
        self.rcon.insert(id, Probe::Checking);
        let secret = self.secret(id, cx);
        let epoch = self.epoch;
        let tokio = crate::rt::Tokio::handle(cx);
        self.tasks.insert(
            format!("probe-{id}"),
            cx.spawn(async move |this, cx| {
                let result = match secret.await {
                    Ok(pw) => {
                        let started = Instant::now();
                        let joined = tokio
                            .spawn(async move {
                                let mut c = RconClient::connect(cfg, pw).await?;
                                c.disconnect().await;
                                Ok::<_, RconError>(())
                            })
                            .await;
                        match joined {
                            Ok(Ok(())) => Probe::Online { latency_ms: started.elapsed().as_millis() as u64 },
                            Ok(Err(e)) => Probe::Failed((&e).into()),
                            Err(e) => Probe::Failed(HubError::internal(e)),
                        }
                    }
                    Err(e) => Probe::Failed(e),
                };
                let _ = this.update(cx, |h, cx| {
                    if h.epoch == epoch {
                        h.rcon.insert(id, result);
                        cx.notify();
                    }
                });
            }),
        );
        cx.notify();
    }

    /// Lists the servers of a panel with their resource usage (and players, by server list ping,
    /// for the running ones).
    pub fn refresh_panel(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        if self.mock {
            return;
        }
        let vm = self.panels.entry(id).or_default();
        vm.state = PanelState::Loading;
        let client = self.panel_client(id, cx);
        let epoch = self.epoch;
        let tokio = crate::rt::Tokio::handle(cx);
        self.tasks.insert(
            format!("panel-{id}"),
            cx.spawn(async move |this, cx| {
                let result = match client.await {
                    Ok(client) => tokio.spawn(fetch_panel(client)).await.unwrap_or_else(|e| Err(HubError::internal(e))),
                    Err(e) => Err(e),
                };
                let _ = this.update(cx, |h, cx| {
                    if h.epoch != epoch {
                        return;
                    }
                    let vm = h.panels.entry(id).or_default();
                    match result {
                        Ok((account, servers)) => {
                            vm.account = Some(account);
                            vm.servers = servers;
                            vm.state = PanelState::Ready;
                            h.fetch_icons(id, cx);
                        }
                        Err(e) => {
                            if e.kind == FailKind::Auth {
                                // A revoked key: rebuild the client after "Update key".
                                h.clients.remove(&id);
                            }
                            vm.state = PanelState::Failed(e);
                        }
                    }
                    cx.notify();
                });
            }),
        );
        cx.notify();
    }

    /// Optional periodic refresh: every [`BACKGROUND_REFRESH`] while the Hub home is visible, the
    /// preference is on and no game is running.
    fn start_refresh_timer(&mut self, cx: &mut Context<Self>) {
        if self.refresh_timer.is_some() {
            return;
        }
        self.refresh_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BACKGROUND_REFRESH).await;
                let Ok(()) = this.update(cx, |h, cx| {
                    let visible = h.last_seen.is_some_and(|t| t.elapsed() < Duration::from_secs(5));
                    let game_running = !crate::services::AppModels::get(cx).sessions.read(cx).sessions.is_empty();
                    if h.prefs.background_refresh && visible && !game_running && enabled(cx) {
                        h.refresh_all(cx);
                    }
                }) else {
                    return;
                };
            }
        }));
    }

    // -----------------------------------------------------------------------
    // Saving connections

    /// Creates or updates a connection. `secret = None` keeps the stored one (edit).
    pub fn save_connection(
        &mut self,
        editing: Option<ConnectionId>,
        draft: ConnectionDraft,
        secret: Option<SecretString>,
        cx: &mut Context<Self>,
    ) -> Task<Result<SavedConnection, HubError>> {
        if self.mock {
            let conn = mock::save(self, editing, draft);
            cx.notify();
            return Task::ready(Ok(conn));
        }
        let Some(store) = self.store.clone() else {
            return Task::ready(Err(self.load_error.clone().unwrap_or_else(|| HubError::internal("store not loaded"))));
        };
        let vault = self.vault.clone();
        let task = crate::rt::spawn_blocking(cx, move || {
            let r = match (editing, secret) {
                (Some(id), s) => store.update(id, draft, s.as_ref()),
                (None, Some(s)) => store.create(draft, &s),
                (None, None) => Err(ConnectionError::InvalidSecret),
            };
            let list = store.list();
            let count = vault.map(|v| count_secrets(&store, &v)).unwrap_or(0);
            (r, list, count)
        });
        cx.spawn(async move |this, cx| {
            let (r, list, count) = task.await.map_err(HubError::internal)?;
            let saved = r.map_err(|e| HubError::from(&e))?;
            let _ = this.update(cx, |h, cx| {
                h.connections = list;
                h.secret_count = count;
                h.clients.remove(&saved.id);
                h.refresh(saved.id, cx);
                cx.notify();
            });
            Ok(saved)
        })
    }

    pub fn delete_connection(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        let key = id.to_string();
        self.update_prefs(cx, |p| p.forget(&key));
        self.clients.remove(&id);
        self.rcon.remove(&id);
        self.panels.remove(&id);
        if self.mock {
            self.connections.retain(|c| c.id != id);
            cx.notify();
            return;
        }
        let Some(store) = self.store.clone() else { return };
        let vault = self.vault.clone();
        let task = crate::rt::spawn_blocking(cx, move || {
            let r = store.delete(id);
            let count = vault.map(|v| count_secrets(&store, &v)).unwrap_or(0);
            (r, store.list(), count)
        });
        self.tasks.insert(
            format!("delete-{id}"),
            cx.spawn(async move |this, cx| {
                let Ok((r, list, count)) = task.await else { return };
                if let Err(e) = &r {
                    tracing::warn!("could not delete the connection: {e}");
                }
                let _ = this.update(cx, |h, cx| {
                    h.connections = list;
                    h.secret_count = count;
                    if let Err(e) = r {
                        let err = job_error(&(&e).into());
                        crate::services::AppModels::get(cx).toasts.update(cx, |t, cx| {
                            t.error(&err, cx);
                        });
                    }
                    cx.notify();
                });
            }),
        );
    }

    /// Deletes every stored password/API key (the connections stay; they ask for it again).
    pub fn remove_all_credentials(&mut self, cx: &mut Context<Self>) {
        self.clients.clear();
        if self.mock {
            self.secret_count = 0;
            cx.notify();
            return;
        }
        let (Some(vault), Some(store)) = (self.vault.clone(), self.store.clone()) else { return };
        let task = crate::rt::spawn_blocking(cx, move || {
            for c in store.list() {
                if let Err(e) = vault.delete(&c.id.secret_key()) {
                    tracing::warn!("could not remove a server hub secret: {e}");
                }
            }
            count_secrets(&store, &vault)
        });
        self.tasks.insert(
            "remove-credentials".into(),
            cx.spawn(async move |this, cx| {
                let count = task.await.unwrap_or(0);
                let _ = this.update(cx, |h, cx| {
                    h.secret_count = count;
                    h.refresh_all(cx);
                    cx.notify();
                });
            }),
        );
    }

    /// "Test connection" of the add/edit dialog. `secret = None` uses the stored one (edit).
    pub fn test_connection(
        &mut self,
        editing: Option<ConnectionId>,
        target: ConnectionTarget,
        secret: Option<SecretString>,
        cx: &mut Context<Self>,
    ) -> Task<Result<TestResult, HubError>> {
        if self.mock {
            return Task::ready(Ok(mock::test_result(&target)));
        }
        let secret_task = match (secret, editing) {
            (Some(s), _) => Task::ready(Ok(s)),
            (None, Some(id)) => self.secret(id, cx),
            (None, None) => Task::ready(Err(HubError::missing_secret())),
        };
        let http = Services::get(cx).http.clone();
        let tokio = crate::rt::Tokio::handle(cx);
        cx.background_executor().spawn(async move {
            let secret = secret_task.await?;
            let joined = tokio
                .spawn(async move {
                    match target {
                        ConnectionTarget::Rcon { host, port } => {
                            let cfg = hermes_servers::RconConfig::new(host, port);
                            let started = Instant::now();
                            let mut c = RconClient::connect(cfg, secret).await.map_err(|e| HubError::from(&e))?;
                            let latency_ms = started.elapsed().as_millis() as u64;
                            let scope = c.network_scope();
                            c.disconnect().await;
                            Ok(TestResult::Rcon { latency_ms, scope })
                        }
                        ConnectionTarget::Panel { url, allow_insecure_localhost, .. } => {
                            let cfg = PanelConfig { allow_insecure_localhost, ..PanelConfig::default() };
                            let client = PanelClient::new(http, &url, secret, cfg).map_err(|e| HubError::from(&e))?;
                            let account = client.account().await.map_err(|e| HubError::from(&e))?;
                            let servers = client.list_all_servers().await.map_err(|e| HubError::from(&e))?;
                            Ok(TestResult::Panel { account: account.username, servers })
                        }
                    }
                })
                .await;
            joined.unwrap_or_else(|e| Err(HubError::internal(e)))
        })
    }

    /// Loads the `server-icon.png` of each server of a panel (disk cache first, then the
    /// panel's file API, read-only). Missing icons are not retried in this session.
    fn fetch_icons(&mut self, conn: ConnectionId, cx: &mut Context<Self>) {
        let ids: Vec<String> = self
            .panels
            .get(&conn)
            .map(|p| p.servers.iter().map(|s| s.server.identifier.clone()).collect())
            .unwrap_or_default();
        let wanted: Vec<String> = ids.into_iter().filter(|i| self.icons_tried.insert((conn, i.clone()))).collect();
        if wanted.is_empty() {
            return;
        }
        let cache_dir = Services::get(cx).dirs.cache.join("server-icons");
        let client = self.panel_client(conn, cx);
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            let Ok(client) = client.await else { return };
            for ident in wanted {
                let file = cache_dir.join(logic::icon_cache_name(&conn.to_string(), &ident));
                let cached = std::fs::read(&file).ok().filter(|b| logic::is_icon_png(b));
                let bytes = match cached {
                    Some(b) => Some(b),
                    None => {
                        let (c, i) = (client.clone(), ident.clone());
                        let r = cx
                            .update(|cx| {
                                crate::rt::spawn(cx, async move {
                                    match hermes_servers::panel::ServerId::new(i) {
                                        Ok(id) => c.server_icon(&id).await.ok().flatten(),
                                        Err(_) => None,
                                    }
                                })
                            })
                            .await
                            .ok()
                            .flatten();
                        if let Some(b) = &r {
                            let _ = std::fs::create_dir_all(&cache_dir);
                            let _ = hermes_store::write_atomic(&file, b);
                        }
                        r
                    }
                };
                let Some(bytes) = bytes.filter(|b| logic::is_icon_png(b)) else { continue };
                let image = Arc::new(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, bytes));
                let _ = this.update(cx, |h, cx| {
                    if h.epoch == epoch {
                        h.icons.insert((conn, ident), image);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// The panel server's own icon, when it has one.
    pub fn server_icon(&self, conn: ConnectionId, identifier: &str) -> Option<Arc<gpui_kit::Image>> {
        self.icons.get(&(conn, identifier.to_owned())).cloned()
    }

    /// Display name of a panel server: the local alias, else the panel's name.
    pub fn server_name(&self, conn: ConnectionId, server: &Server) -> String {
        self.prefs
            .alias(&conn.to_string(), &server.identifier)
            .map(str::to_owned)
            .unwrap_or_else(|| server.name.clone())
    }

    pub fn panel_server(&self, conn: ConnectionId, identifier: &str) -> Option<&PanelServerVm> {
        self.panels.get(&conn)?.servers.iter().find(|s| s.server.identifier == identifier)
    }

    /// Connections with a failure (rail badge).
    pub fn failing(&self) -> usize {
        self.rcon.values().filter(|p| matches!(p, Probe::Failed(_))).count()
            + self.panels.values().filter(|p| matches!(p.state, PanelState::Failed(_))).count()
    }
}

fn count_secrets(store: &Store, vault: &Secrets) -> usize {
    store.list().iter().filter(|c| vault.get(&c.id.secret_key()).ok().flatten().is_some()).count()
}

/// Account name, servers and their usage (runs on tokio).
async fn fetch_panel(client: PanelClient) -> Result<(String, Vec<PanelServerVm>), HubError> {
    let account = client.account().await.map_err(|e| HubError::from(&e))?;
    let servers = client.list_all_servers().await.map_err(|e| HubError::from(&e))?;
    let mut out = Vec::with_capacity(servers.len());
    for server in servers {
        let usage = match server.id() {
            Ok(id) => client.resources(&id).await.ok(),
            Err(_) => None,
        };
        let mut vm = PanelServerVm { server, usage, ping: None };
        if vm.state() == PowerState::Running
            && let Some(addr) = vm.address()
            && let crate::services::servers::PingState::Online { players, version, .. } =
                crate::services::servers::ping_address(addr).await
        {
            vm.ping = Some(PingInfo { players, version });
        }
        out.push(vm);
    }
    Ok((account.username, out))
}

/// Label of a panel flavour ("Pterodactyl" / "Pelican"): product names, not translated.
pub fn flavor_label(f: PanelFlavor) -> &'static str {
    match f {
        PanelFlavor::Pterodactyl => "Pterodactyl",
        PanelFlavor::Pelican => "Pelican",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_actionable_kinds() {
        let e: HubError = (&RconError::Timeout(RconOperation::Connect)).into();
        assert_eq!(e.kind, FailKind::Timeout);
        assert_eq!(e.message.id, "servers-rcon-timeout");
        let e: HubError = (&RconError::AuthFailed).into();
        assert_eq!(e.kind, FailKind::Auth);
        let e: HubError = (&RconError::ConnectionRefused { host: "h".into(), port: 1 }).into();
        assert_eq!(e.kind, FailKind::Refused);
        let e: HubError = (&PanelError::Unauthorized).into();
        assert_eq!(e.kind, FailKind::Auth);
        let e: HubError = (&ConnectionError::Panel(PanelError::Timeout)).into();
        assert_eq!(e.kind, FailKind::Timeout);
        assert_eq!(HubError::missing_secret().kind, FailKind::MissingSecret);
    }
}
