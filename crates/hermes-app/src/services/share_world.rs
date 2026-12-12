//! Share world (opt-in, `[features] share_world`): play with friends on a world opened to LAN
//! through a peer-to-peer tunnel ([`hermes_tunnel`]), without router ports or a server.
//!
//! [`ShareWorld`] owns the tunnel sessions for the whole process: they stay open while the
//! window is closed or hidden in the tray, and end when the process quits or the feature is
//! turned off. One [`ShareNode`] (one iroh endpoint, the identity kept in the encrypted vault)
//! serves both roles. Nothing here runs until the user starts sharing or joins.
//!
//! Preferences live in `<data>/share-world/prefs.toml`, the blocklist in
//! `<data>/share-world/blocklist.json`; the identity and the kept invite secret in the vault.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use hermes_core::{Localize, Message, Permission, SandboxProfile};
use hermes_store::{DataDirs, SecretStore};
use hermes_tunnel::{
    BlockedPeer, Blocklist, GuestOptions, GuestSession, GuestSnapshot, HostOptions, HostSession, HostSnapshot,
    InviteSecret, NodeConfig, PeerId, ShareNode, Ticket,
};
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;

use crate::services::{AppModels, Services, ToastKind};
use crate::settings::AppSettings;
use crate::tray::model::TrayShare;

/// Whether Share world is enabled in `config.toml`.
pub fn enabled(cx: &App) -> bool {
    cx.global::<AppSettings>().config.features.share_world
}

/// Turns the feature on or off (persisted). Turning it off ends every tunnel.
pub fn set_enabled(on: bool, cx: &mut App) {
    cx.global_mut::<AppSettings>().config.features.share_world = on;
    AppSettings::save(cx);
    crate::services::shortcuts::refresh_bindings(cx);
    if !on && let Some(m) = ShareWorld::existing(cx) {
        m.update(cx, |m, cx| m.shutdown(cx));
    }
    cx.refresh_windows();
}

/// What the tray shows (nothing while idle).
pub fn tray_state(cx: &App) -> Option<TrayShare> {
    let m = ShareWorld::existing(cx)?;
    let m = m.read(cx);
    if let Some(h) = m.host_snapshot() {
        return Some(TrayShare::Hosting { peers: h.peers.len() });
    }
    m.guest_snapshot().filter(|g| !g.phase.is_finished()).map(|_| TrayShare::Joined)
}

/// Stops sharing and disconnects (tray menu).
pub fn stop_all(cx: &mut App) {
    if let Some(m) = ShareWorld::existing(cx) {
        m.update(cx, |m, cx| {
            m.stop_hosting(cx);
            m.disconnect(cx);
        });
    }
}

// ---------------------------------------------------------------------------
// Preferences

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SharePrefs {
    pub schema_version: u32,
    /// New guests wait for the host's approval.
    pub manual_approval: bool,
    /// Keep the same invite code between sessions (the secret is kept in the vault).
    pub keep_code: bool,
    /// Last nickname sent as a guest (`None` = the active account's name).
    pub nickname: Option<String>,
    /// Instance of the last "Add to server list".
    pub guest_instance: Option<String>,
}

impl Default for SharePrefs {
    fn default() -> Self {
        Self { schema_version: 1, manual_approval: true, keep_code: false, nickname: None, guest_instance: None }
    }
}

const MAX_PREFS_BYTES: u64 = 64 * 1024;

impl SharePrefs {
    fn dir(dirs: &DataDirs) -> PathBuf {
        dirs.root.join("share-world")
    }

    fn load(path: &Path) -> Self {
        match std::fs::metadata(path) {
            Ok(m) if m.len() <= MAX_PREFS_BYTES => hermes_store::read_toml(path).unwrap_or_else(|e| {
                tracing::warn!("share world preferences unreadable, using defaults: {e}");
                Self::default()
            }),
            _ => Self::default(),
        }
    }
}

// ---------------------------------------------------------------------------
// Sandbox checks

/// Whether a game of this instance can connect to the guest's local address
/// (`127.0.0.1`): no AppContainer, or network "Allow all" plus "Servers on this PC".
pub fn reaches_local_address(config: &hermes_core::InstanceConfig) -> LocalAccess {
    let p = config.sandbox.resolve();
    if p.profile == SandboxProfile::Off || !cfg!(windows) {
        return LocalAccess::Yes;
    }
    if p.network != hermes_core::sandbox::NetworkPolicy::AllowAll {
        return LocalAccess::NetworkRestricted;
    }
    if p.loopback == Permission::Allow { LocalAccess::Yes } else { LocalAccess::LoopbackDenied }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalAccess {
    Yes,
    /// "Servers on this PC" is denied (Strict): one click allows it for the instance.
    LoopbackDenied,
    /// The instance's network policy is not "Allow all": changed in its sandbox settings.
    NetworkRestricted,
}

/// A world opened to LAN by a running game (port read from its log).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanWorld {
    pub instance_id: String,
    pub instance_name: String,
    pub port: u16,
    /// The game runs in an AppContainer: this PC cannot reach its world.
    pub isolated: bool,
}

/// Running games that opened their world to LAN.
pub fn lan_worlds(cx: &App) -> Vec<LanWorld> {
    AppModels::get(cx)
        .sessions
        .read(cx)
        .sessions
        .iter()
        .filter(|s| s.is_running())
        .filter_map(|s| {
            s.lan_port.map(|port| LanWorld {
                instance_id: s.instance_id.clone(),
                instance_name: s.instance_name.clone(),
                port,
                isolated: s.isolated,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Model

type Secrets = Arc<dyn SecretStore>;

pub struct ShareWorld {
    mock: bool,
    prefs: SharePrefs,
    dir: Option<PathBuf>,
    vault: Option<Secrets>,
    blocklist: Arc<Mutex<Blocklist>>,
    /// Bound on first use; shared by both roles.
    node: Arc<OnceCell<ShareNode>>,
    host: Option<Arc<HostSession>>,
    host_snap: Option<HostSnapshot>,
    host_starting: bool,
    pub host_error: Option<Message>,
    guest: Option<GuestSession>,
    guest_snap: Option<GuestSnapshot>,
    guest_starting: bool,
    pub guest_error: Option<Message>,
    /// The last join, for "Try again".
    last_join: Option<(Ticket, String, Option<u16>)>,
    blocklist_revision: u64,
    tasks: Vec<Task<()>>,
    _quit: Option<gpui_kit::Subscription>,
}

struct ShareGlobal(Entity<ShareWorld>);

impl Global for ShareGlobal {}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl ShareWorld {
    /// The model, created on first use.
    pub fn get(cx: &mut App) -> Entity<ShareWorld> {
        if let Some(g) = cx.try_global::<ShareGlobal>() {
            return g.0.clone();
        }
        let s = Services::get(cx);
        let mock = s.mock;
        let (dir, vault, blocklist) = if mock {
            (None, None, Blocklist::in_memory())
        } else {
            let dir = SharePrefs::dir(&s.dirs);
            let vault: Secrets = crate::services::tokens::shared_vault(&s.dirs, s.custom_root);
            // Small files: read once, synchronously, the first time the screen opens.
            let blocklist = Blocklist::load(dir.join("blocklist.json"));
            (Some(dir), Some(vault), blocklist)
        };
        let prefs = dir.as_ref().map(|d| SharePrefs::load(&d.join("prefs.toml"))).unwrap_or_default();
        let entity = cx.new(|_| ShareWorld {
            mock,
            prefs,
            dir,
            vault,
            blocklist: Arc::new(Mutex::new(blocklist)),
            node: Arc::new(OnceCell::new()),
            host: None,
            host_snap: None,
            host_starting: false,
            host_error: None,
            guest: None,
            guest_snap: None,
            guest_starting: false,
            guest_error: None,
            last_join: None,
            blocklist_revision: 0,
            tasks: Vec::new(),
            _quit: None,
        });
        // Quitting: tell guests the host stopped (instead of letting them retry) and close the
        // endpoint cleanly.
        let quit = entity.update(cx, |_, cx| cx.on_app_quit(|m: &mut ShareWorld, cx| m.on_quit(cx)));
        entity.update(cx, |m, _| m._quit = Some(quit));
        cx.set_global(ShareGlobal(entity.clone()));
        cx.observe(&entity, |_, cx| {
            if cx.try_global::<crate::tray::Tray>().is_some() {
                crate::tray::sync(cx);
            }
        })
        .detach();
        entity
    }

    pub fn existing(cx: &App) -> Option<Entity<ShareWorld>> {
        cx.try_global::<ShareGlobal>().map(|g| g.0.clone())
    }

    pub fn prefs(&self) -> &SharePrefs {
        &self.prefs
    }

    pub fn host_snapshot(&self) -> Option<&HostSnapshot> {
        self.host_snap.as_ref().filter(|s| !s.stopped)
    }

    pub fn guest_snapshot(&self) -> Option<&GuestSnapshot> {
        self.guest_snap.as_ref()
    }

    pub fn host_starting(&self) -> bool {
        self.host_starting
    }

    pub fn guest_starting(&self) -> bool {
        self.guest_starting
    }

    pub fn blocked(&self) -> Vec<BlockedPeer> {
        lock(&self.blocklist).entries().to_vec()
    }

    /// Bumped when the blocklist changes (views re-read [`Self::blocked`]).
    pub fn blocklist_revision(&self) -> u64 {
        self.blocklist_revision
    }

    fn save_prefs(&self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else { return };
        let prefs = self.prefs.clone();
        crate::rt::spawn_blocking(cx, move || {
            if let Err(e) = hermes_store::write_toml(&dir.join("prefs.toml"), &prefs) {
                tracing::warn!("could not save the share world preferences: {e}");
            }
        })
        .detach();
    }

    fn keep_task(&mut self, task: Task<()>) {
        self.tasks.retain(|t| !t.is_ready());
        self.tasks.push(task);
    }

    /// The shared node: bound on first use (the identity comes from the vault).
    fn node_future(&self) -> impl std::future::Future<Output = Result<ShareNode, hermes_tunnel::TunnelError>> + use<> {
        let cell = self.node.clone();
        let vault = self.vault.clone();
        async move { cell.get_or_try_init(|| ShareNode::open(vault, NodeConfig::default())).await.cloned() }
    }

    // ---- host

    pub fn set_manual_approval(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.manual_approval = on;
        if let Some(h) = &self.host {
            h.set_manual_approval(on);
        }
        self.save_prefs(cx);
        cx.notify();
    }

    /// Keep (or stop keeping) the invite code between sessions.
    pub fn set_keep_code(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.keep_code = on;
        self.save_prefs(cx);
        let current = self.host_snapshot().map(|s| s.ticket.secret.clone());
        if let Some(vault) = self.vault.clone() {
            crate::rt::spawn_blocking(cx, move || {
                let r = if on {
                    current.map_or(Ok(()), |s| hermes_tunnel::save_invite_secret(vault.as_ref(), Some(&s)))
                } else {
                    hermes_tunnel::save_invite_secret(vault.as_ref(), None)
                };
                if let Err(e) = r {
                    tracing::warn!("share world: could not update the kept invite code: {e}");
                }
            })
            .detach();
        }
        cx.notify();
    }

    /// Starts sharing the world on `127.0.0.1:<port>`.
    pub fn start_hosting(&mut self, port: u16, cx: &mut Context<Self>) {
        if self.host.is_some() || self.host_starting {
            return;
        }
        self.host_starting = true;
        self.host_error = None;
        cx.notify();
        let node = self.node_future();
        let vault = self.vault.clone();
        let keep = self.prefs.keep_code;
        let manual = self.prefs.manual_approval;
        let blocklist = self.blocklist.clone();
        let work = crate::rt::spawn(cx, async move {
            let node = node.await?;
            let secret = match (keep, vault) {
                (true, Some(vault)) => tokio::task::spawn_blocking(move || {
                    let kept = hermes_tunnel::load_invite_secret(vault.as_ref()).ok().flatten();
                    kept.unwrap_or_else(|| {
                        let s = InviteSecret::generate();
                        if let Err(e) = hermes_tunnel::save_invite_secret(vault.as_ref(), Some(&s)) {
                            tracing::warn!("share world: could not keep the invite code: {e}");
                        }
                        s
                    })
                })
                .await
                .map_err(|_| hermes_tunnel::TunnelError::Task)?,
                _ => InviteSecret::generate(),
            };
            node.host(HostOptions {
                lan_port: port,
                secret,
                manual_approval: manual,
                blocklist,
                ticket_addrs: Vec::new(),
            })
            .await
        });
        let task = cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |m, cx| {
                m.host_starting = false;
                match result {
                    Ok(Ok(session)) => m.attach_host(session, cx),
                    Ok(Err(e)) => {
                        tracing::info!("share world: could not start sharing: {e}");
                        m.host_error = Some(e.message());
                    }
                    Err(_) => m.host_error = Some(Message::new("tunnel-internal")),
                }
                cx.notify();
            });
        });
        self.keep_task(task);
    }

    fn attach_host(&mut self, session: HostSession, cx: &mut Context<Self>) {
        let mut rx = session.subscribe();
        self.host_snap = Some(rx.borrow().clone());
        self.host = Some(Arc::new(session));
        let task = cx.spawn(async move |this, cx| {
            while rx.changed().await.is_ok() {
                let snap = rx.borrow_and_update().clone();
                if this
                    .update(cx, |m, cx| {
                        m.host_snap = Some(snap);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        self.keep_task(task);
    }

    pub fn stop_hosting(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.host.take() {
            h.stop();
        }
        self.host_snap = None;
        self.host_error = None;
        cx.notify();
    }

    /// Replaces the invite code: the old one stops working; guests already in stay.
    pub fn regenerate_code(&mut self, cx: &mut Context<Self>) {
        let Some(h) = &self.host else { return };
        let secret = InviteSecret::generate();
        h.set_secret(secret.clone());
        if self.prefs.keep_code
            && let Some(vault) = self.vault.clone()
        {
            crate::rt::spawn_blocking(cx, move || hermes_tunnel::save_invite_secret(vault.as_ref(), Some(&secret)))
                .detach();
        }
        cx.notify();
    }

    pub fn set_lan_port(&mut self, port: u16, cx: &mut Context<Self>) {
        if let Some(h) = &self.host {
            h.set_lan_port(port);
        }
        cx.notify();
    }

    pub fn approve(&mut self, id: &PeerId) {
        if let Some(h) = &self.host {
            h.approve(id);
        }
    }

    pub fn decline(&mut self, id: &PeerId) {
        if let Some(h) = &self.host {
            h.decline(id);
        }
    }

    pub fn kick(&mut self, id: &PeerId) {
        if let Some(h) = &self.host {
            h.kick(id);
        }
    }

    /// Blocks a connected or pending peer (saved to the blocklist) and disconnects it.
    pub fn block(&mut self, id: PeerId, cx: &mut Context<Self>) {
        let Some(h) = self.host.clone() else { return };
        let work = crate::rt::spawn_blocking(cx, move || h.block(&id));
        let task = cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |m, cx| {
                m.blocklist_revision += 1;
                if let Ok(Err(e)) = result {
                    toast(cx, ToastKind::Error, e.message());
                }
                cx.notify();
            });
        });
        self.keep_task(task);
    }

    pub fn unblock(&mut self, id: PeerId, cx: &mut Context<Self>) {
        let list = self.blocklist.clone();
        let work = crate::rt::spawn_blocking(cx, move || lock(&list).remove(&id));
        let task = cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |m, cx| {
                m.blocklist_revision += 1;
                if let Ok(Err(e)) = result {
                    toast(cx, ToastKind::Error, e.message());
                }
                cx.notify();
            });
        });
        self.keep_task(task);
    }

    // ---- guest

    /// Parses the code and connects. Errors in the form (bad code, nickname) are returned.
    pub fn join(
        &mut self,
        code: &str,
        nickname: &str,
        local_port: Option<u16>,
        cx: &mut Context<Self>,
    ) -> Result<(), Message> {
        let ticket: Ticket = code.parse().map_err(|e: hermes_tunnel::TicketError| e.message())?;
        let nickname =
            hermes_tunnel::validate_nickname(nickname).ok_or_else(|| Message::new("share-nickname-invalid"))?;
        if self.prefs.nickname.as_deref() != Some(nickname.as_str()) {
            self.prefs.nickname = Some(nickname.clone());
            self.save_prefs(cx);
        }
        self.connect(ticket, nickname, local_port, cx);
        Ok(())
    }

    /// Joins again with the last code (after a failure).
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some((ticket, nick, port)) = self.last_join.clone() {
            self.connect(ticket, nick, port, cx);
        }
    }

    fn connect(&mut self, ticket: Ticket, nickname: String, local_port: Option<u16>, cx: &mut Context<Self>) {
        if self.guest_starting {
            return;
        }
        self.guest = None;
        self.guest_snap = None;
        self.guest_error = None;
        self.guest_starting = true;
        self.last_join = Some((ticket.clone(), nickname.clone(), local_port));
        cx.notify();
        let node = self.node_future();
        let work = crate::rt::spawn(cx, async move {
            let node = node.await?;
            node.join(GuestOptions { ticket, nickname, local_port }).await
        });
        let task = cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |m, cx| {
                m.guest_starting = false;
                match result {
                    Ok(Ok(session)) => m.attach_guest(session, cx),
                    Ok(Err(e)) => m.guest_error = Some(e.message()),
                    Err(_) => m.guest_error = Some(Message::new("tunnel-internal")),
                }
                cx.notify();
            });
        });
        self.keep_task(task);
    }

    fn attach_guest(&mut self, session: GuestSession, cx: &mut Context<Self>) {
        let mut rx = session.subscribe();
        self.guest_snap = Some(rx.borrow().clone());
        self.guest = Some(session);
        let task = cx.spawn(async move |this, cx| {
            while rx.changed().await.is_ok() {
                let snap = rx.borrow_and_update().clone();
                let finished = snap.phase.is_finished();
                if this
                    .update(cx, |m, cx| {
                        m.guest_snap = Some(snap);
                        cx.notify();
                    })
                    .is_err()
                    || finished
                {
                    break;
                }
            }
        });
        self.keep_task(task);
    }

    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        if let Some(mut g) = self.guest.take() {
            g.disconnect();
        }
        self.guest_snap = None;
        self.guest_error = None;
        cx.notify();
    }

    /// Back to the join form after a failure (keeps the last code for "Try again").
    pub fn dismiss_guest(&mut self, cx: &mut Context<Self>) {
        self.guest = None;
        self.guest_snap = None;
        self.guest_error = None;
        cx.notify();
    }

    pub fn last_code(&self) -> Option<String> {
        self.last_join.as_ref().map(|(t, _, _)| t.to_string())
    }

    /// Adds `<host nickname> (Hermes)` → the local address to an instance's server list.
    pub fn add_to_server_list(&mut self, instance_id: String, label: String, cx: &mut Context<Self>) {
        let Some(addr) = self.guest_snap.as_ref().map(|s| s.local_addr) else { return };
        if self.prefs.guest_instance.as_deref() != Some(instance_id.as_str()) {
            self.prefs.guest_instance = Some(instance_id.clone());
            self.save_prefs(cx);
        }
        let models = AppModels::get(cx);
        if models.sessions.read(cx).is_running(&instance_id) {
            toast(cx, ToastKind::Warning, Message::new("share-add-server-running"));
            return;
        }
        let Some(inst) = models.instances.read(cx).get(&instance_id).cloned() else { return };
        let (Some(dir), Some(game_dir)) = (inst.dir.clone(), inst.game_dir()) else {
            toast(cx, ToastKind::Info, Message::new("share-add-server-mock"));
            return;
        };
        let address = format!("localhost:{}", addr.port());
        let instance_name = inst.name.clone();
        let work = crate::rt::spawn_blocking(cx, move || {
            let mut list = crate::services::servers::load(&game_dir)?;
            let key = hermes_instance::servers::server_key(&address);
            if let Some(existing) =
                list.servers.iter_mut().find(|e| hermes_instance::servers::server_key(e.ip()) == key)
            {
                existing.set_name(&label);
            } else {
                list.add(hermes_instance::servers::ServerEntry::new(&label, &address));
            }
            crate::services::servers::save(&list, &dir, &game_dir)
        });
        let task = cx.spawn(async move |_, cx| {
            let result = work.await;
            cx.update(|cx| match result {
                Ok(Ok(())) => {
                    toast(cx, ToastKind::Success, Message::new("share-add-server-done").arg("instance", instance_name))
                }
                Ok(Err(e)) => toast(cx, ToastKind::Error, e.message()),
                Err(_) => toast(cx, ToastKind::Error, Message::new("tunnel-internal")),
            });
        });
        self.keep_task(task);
    }

    /// Ends every session (feature turned off).
    pub fn shutdown(&mut self, cx: &mut Context<Self>) {
        self.stop_hosting(cx);
        self.disconnect(cx);
        self.tasks.clear();
        let old = std::mem::replace(&mut self.node, Arc::new(OnceCell::new()));
        if let Some(node) = old.get().cloned() {
            crate::rt::spawn(cx, async move { node.shutdown().await }).detach();
        }
        cx.notify();
    }

    fn on_quit(&mut self, cx: &mut Context<Self>) -> impl std::future::Future<Output = ()> + use<> {
        if let Some(h) = self.host.take() {
            h.stop();
        }
        if let Some(mut g) = self.guest.take() {
            g.disconnect();
        }
        let close = self.node.get().cloned().map(|node| crate::rt::spawn(cx, async move { node.shutdown().await }));
        async move {
            if let Some(task) = close {
                let _ = task.await;
            }
        }
    }

    pub fn is_mock(&self) -> bool {
        self.mock
    }
}

fn toast(cx: &mut App, kind: ToastKind, message: Message) {
    AppModels::get(cx).toasts.update(cx, |t, cx| {
        t.push(kind, message, None, cx);
    });
}
