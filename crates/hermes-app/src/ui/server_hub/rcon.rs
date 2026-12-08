//! RCON console (frame 21) and its connection states (frame 32): command history (↑/↓, Ctrl+R),
//! Tab completion of common commands and player names, quick-action chips, `stop` with
//! confirmation, and the player list refreshed with `list`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use hermes_core::Message;
use hermes_servers::text::StyledText;
use hermes_servers::{ConnectionId, ConnectionTarget, NetworkScope, RconClient, RconError};

use super::{Dialog, btn, meta_chip, tile};
use crate::app::{HermesApp, Route};
use crate::i18n::{I18n, t, ta};
use crate::services::server_hub::logic::{self, CommandHistory, Completion, ConsoleTone, PlayerList};
use crate::services::server_hub::{self as hub, FailKind, HubError, HubModel};
use crate::theme::{Palette, colors};
use crate::ui::kit::activatable;
use crate::ui::widgets::{ButtonKind, icon, keycap};

/// Largest number of console entries kept.
const MAX_ENTRIES: usize = 2000;
/// Player list refresh interval while connected.
const LIST_EVERY: Duration = Duration::from_secs(30);
/// Delay before an automatic reconnection attempt after a network failure.
const RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq)]
pub enum RconState {
    Idle,
    Connecting,
    /// Public address not accepted yet: waits for the explicit confirmation.
    NeedsConfirm(NetworkScope),
    Connected {
        latency_ms: u64,
    },
    Failed {
        error: HubError,
        attempts: u32,
        at: String,
    },
}

#[derive(Debug, Clone)]
pub enum EntryKind {
    Command(String),
    Reply(StyledText),
    Error(Message),
    Info(Message),
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub time: String,
    pub kind: EntryKind,
}

pub struct RconConsole {
    pub conn: ConnectionId,
    pub state: RconState,
    client: Option<Arc<tokio::sync::Mutex<RconClient>>>,
    pub entries: Vec<Entry>,
    pub history: CommandHistory,
    pub input: Entity<InputState>,
    pub players: Option<PlayerList>,
    /// When each online player was first seen online in this session.
    online_since: HashMap<String, Instant>,
    /// Players seen this session who are offline now (name, when they left).
    pub left: Vec<(String, Instant)>,
    /// Open completion popup (after Tab) and its selection.
    pub completions: Vec<Completion>,
    pub completion_index: usize,
    /// Ctrl+R search position.
    search_at: Option<usize>,
    pub started: Option<Instant>,
    pub auto_retry: bool,
    pub retry_at: Option<Instant>,
    pub scroll: ScrollHandle,
    last_list: Option<Instant>,
    connect_task: Option<Task<()>>,
    command_tasks: Vec<Task<()>>,
    ticker: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl RconConsole {
    pub fn new(conn: ConnectionId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            // Screenshot of frame 21 (completion popup).
            if crate::services::Services::get(cx).mock
                && std::env::var("HERMES_MOCK_HUB").is_ok_and(|v| v == "complete")
            {
                s.set_value("whitelist add Ste", window, cx);
            }
            s
        });
        let subs = vec![cx.subscribe_in(&input, window, |this: &mut Self, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => this.submit(window, cx),
            InputEvent::Change => {
                this.search_at = None;
                if !this.completions.is_empty() {
                    this.update_completions(cx);
                }
                cx.notify();
            }
            _ => {}
        })];
        Self {
            conn,
            state: RconState::Idle,
            client: None,
            entries: Vec::new(),
            history: CommandHistory::default(),
            input,
            players: None,
            online_since: HashMap::new(),
            left: Vec::new(),
            completions: Vec::new(),
            completion_index: 0,
            search_at: None,
            started: None,
            auto_retry: true,
            retry_at: None,
            scroll: ScrollHandle::new(),
            last_list: None,
            connect_task: None,
            command_tasks: Vec::new(),
            ticker: None,
            _subs: subs,
        }
    }

    fn mock(cx: &App) -> bool {
        crate::services::Services::get(cx).mock
    }

    /// Disconnects and stops every task.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.connect_task = None;
        self.command_tasks.clear();
        self.ticker = None;
        self.retry_at = None;
        if let Some(client) = self.client.take() {
            crate::rt::spawn(cx, async move { client.lock().await.disconnect().await }).detach();
        }
        self.state = RconState::Idle;
        self.started = None;
        cx.notify();
    }

    fn push(&mut self, kind: EntryKind) {
        self.entries.push(Entry { time: super::clock_now(), kind });
        if self.entries.len() > MAX_ENTRIES {
            let extra = self.entries.len() - MAX_ENTRIES;
            self.entries.drain(..extra);
        }
        self.scroll.scroll_to_bottom();
    }

    /// Starts connecting: checks the network scope first (public addresses need the user's
    /// confirmation once), then reads the password from the vault and logs in.
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        if Self::mock(cx) {
            if self.conn == hub::mock::rcon_public_id() {
                // Frame 32: the VPS that does not answer.
                self.state = RconState::Failed {
                    error: HubError {
                        kind: FailKind::Timeout,
                        message: Message::new("servers-rcon-timeout").arg("operation", "connect"),
                        technical: "connect timed out (10 s)".into(),
                    },
                    attempts: 3,
                    at: "22:14:05".into(),
                };
                self.retry_at = Some(Instant::now() + Duration::from_secs(25));
                self.start_ticker(cx);
                cx.notify();
                return;
            }
            self.connected(3, cx);
            if self.entries.is_empty() {
                self.seed_mock();
            }
            return;
        }
        let model = HubModel::get(cx);
        let Some(conn) = model.read(cx).connection(self.conn).cloned() else { return };
        let Some(cfg) = conn.target.rcon_config() else { return };
        let accepted = model.read(cx).public_rcon_accepted(&conn);
        self.state = RconState::Connecting;
        self.retry_at = None;
        let secret = model.read(cx).secret(self.conn, cx);
        let host = cfg.host.clone();
        let port = cfg.port;
        let resolve = crate::rt::spawn(cx, async move { resolve_scope(&host, port).await });
        self.connect_task = Some(cx.spawn(async move |this, cx| {
            let scope = resolve.await.unwrap_or(NetworkScope::Unresolved);
            if logic::rcon_needs_confirmation(scope, accepted) {
                let _ = this.update(cx, |s, cx| {
                    s.state = RconState::NeedsConfirm(scope);
                    cx.notify();
                });
                return;
            }
            let pw = match secret.await {
                Ok(pw) => pw,
                Err(e) => {
                    let _ = this.update(cx, |s, cx| s.failed(e, cx));
                    return;
                }
            };
            let started = Instant::now();
            let task = cx.update(|cx| crate::rt::spawn(cx, RconClient::connect(cfg, pw)));
            let result = task.await;
            let _ = this.update(cx, |s, cx| match result {
                Ok(Ok(client)) => {
                    s.client = Some(Arc::new(tokio::sync::Mutex::new(client)));
                    s.connected(started.elapsed().as_millis() as u64, cx);
                }
                Ok(Err(e)) => s.failed((&e).into(), cx),
                Err(e) => s.failed(HubError::internal(e), cx),
            });
        }));
        cx.notify();
    }

    fn connected(&mut self, latency_ms: u64, cx: &mut Context<Self>) {
        self.state = RconState::Connected { latency_ms };
        self.started = Some(Instant::now());
        let conn = self.conn;
        HubModel::get(cx).update(cx, |h, cx| {
            h.rcon.insert(conn, hub::Probe::Online { latency_ms });
            h.touch(conn, cx);
        });
        self.refresh_players(cx);
        self.start_ticker(cx);
        cx.notify();
    }

    fn failed(&mut self, error: HubError, cx: &mut Context<Self>) {
        let attempts = match &self.state {
            RconState::Failed { attempts, .. } => attempts + 1,
            _ => 1,
        };
        let retryable = matches!(error.kind, FailKind::Timeout | FailKind::Refused | FailKind::Unreachable);
        self.retry_at = (self.auto_retry && retryable).then(|| Instant::now() + RETRY_AFTER);
        let conn = self.conn;
        let probe_error = error.clone();
        HubModel::get(cx).update(cx, |h, cx| {
            h.rcon.insert(conn, hub::Probe::Failed(probe_error));
            cx.notify();
        });
        self.state = RconState::Failed { error, attempts, at: super::clock_now() };
        self.client = None;
        self.start_ticker(cx);
        cx.notify();
    }

    /// One-second ticker: session clock, auto-retry countdown, periodic `list`.
    fn start_ticker(&mut self, cx: &mut Context<Self>) {
        if self.ticker.is_some() {
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(()) = this.update(cx, |s, cx| {
                    match &s.state {
                        RconState::Connected { .. } => {
                            let due = s.last_list.is_none_or(|t| t.elapsed() >= LIST_EVERY);
                            let game_running =
                                !crate::services::AppModels::get(cx).sessions.read(cx).sessions.is_empty();
                            if due && !game_running {
                                s.refresh_players(cx);
                            }
                        }
                        RconState::Failed { .. } if s.retry_at.is_some_and(|t| Instant::now() >= t) => {
                            s.retry_at = None;
                            s.connect(cx);
                        }
                        _ => {}
                    }
                    cx.notify();
                }) else {
                    return;
                };
            }
        }));
    }

    /// Runs `list` without echoing it and updates the player panel.
    pub fn refresh_players(&mut self, cx: &mut Context<Self>) {
        self.last_list = Some(Instant::now());
        if Self::mock(cx) {
            let reply = hub::mock::rcon_reply("list");
            self.apply_list(&hermes_servers::strip_formatting(&reply));
            cx.notify();
            return;
        }
        let Some(client) = self.client.clone() else { return };
        let task = crate::rt::spawn(cx, async move { client.lock().await.execute("list").await });
        self.command_tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(Ok(resp)) = task.await {
                let _ = this.update(cx, |s, cx| {
                    s.apply_list(&resp.plain());
                    cx.notify();
                });
            }
        }));
        self.command_tasks.retain(|t| !t.is_ready());
    }

    fn apply_list(&mut self, plain: &str) {
        let Some(list) = logic::parse_player_list(plain) else { return };
        let now = Instant::now();
        // Players who left since the last list.
        let gone: Vec<String> = self.online_since.keys().filter(|n| !list.names.contains(n)).cloned().collect();
        for n in gone {
            self.online_since.remove(&n);
            self.left.retain(|(m, _)| m != &n);
            self.left.insert(0, (n, now));
        }
        for n in &list.names {
            self.online_since.entry(n.clone()).or_insert(now);
            self.left.retain(|(m, _)| m != n);
        }
        self.left.truncate(8);
        self.players = Some(list);
    }

    /// Enter: accept the open completion, or send the command.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.completions.is_empty() {
            self.accept_completion(window, cx);
            return;
        }
        let text = self.input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let command = text.trim_start_matches('/').to_owned();
        if command.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("stop"))
            && super::dialog::confirm_enabled(cx)
        {
            // `stop` goes through the confirmation (the input keeps the text until then).
            cx.emit(RconEvent::ConfirmStop);
            return;
        }
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        self.send(command, true, cx);
    }

    /// Sends a command and appends it and its reply to the console.
    pub fn send(&mut self, command: String, echo: bool, cx: &mut Context<Self>) {
        self.history.push(&command);
        if echo {
            self.push(EntryKind::Command(command.clone()));
        }
        if Self::mock(cx) {
            let reply = hub::mock::rcon_reply(&command);
            if command.starts_with("list") {
                self.apply_list(&hermes_servers::strip_formatting(&reply));
            }
            self.push(EntryKind::Reply(StyledText::parse(&reply)));
            cx.notify();
            return;
        }
        let Some(client) = self.client.clone() else {
            self.push(EntryKind::Error(Message::new("servers-rcon-disconnected")));
            cx.notify();
            return;
        };
        let cmd = command.clone();
        let task = crate::rt::spawn(cx, async move { client.lock().await.execute(&cmd).await });
        self.command_tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                match r {
                    Ok(Ok(resp)) => {
                        if command.split_whitespace().next() == Some("list") {
                            s.apply_list(&resp.plain());
                        }
                        let styled = resp.styled();
                        if styled.is_empty() {
                            s.push(EntryKind::Info(Message::new("hub-rcon-no-output")));
                        } else {
                            s.push(EntryKind::Reply(styled));
                        }
                    }
                    Ok(Err(e)) => {
                        let lost = e.is_connection_error() && !matches!(e, RconError::Timeout(_));
                        s.push(EntryKind::Error(hermes_core::Localize::message(&e)));
                        if lost && !matches!(e, RconError::AuthFailed) {
                            // The next command reconnects (auto_reconnect); nothing else to do.
                            tracing::debug!("RCON command failed: {e}");
                        }
                    }
                    Err(e) => s.push(EntryKind::Error(Message::new("error-internal").arg("detail", e.to_string()))),
                }
                cx.notify();
            });
        }));
        self.command_tasks.retain(|t| !t.is_ready());
        cx.notify();
    }

    /// Players for completion: online first, then recently seen, then names from the history.
    fn known_players(&self) -> Vec<String> {
        let mut out: Vec<String> = self.players.as_ref().map(|p| p.names.clone()).unwrap_or_default();
        out.extend(self.left.iter().map(|(n, _)| n.clone()));
        for e in self.history.entries().iter().rev() {
            let words: Vec<&str> = e.split_whitespace().collect();
            if let Some(last) = words.last()
                && words.len() >= 2
                && last.len() >= 3
                && last.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                out.push((*last).to_owned());
            }
        }
        out
    }

    fn update_completions(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        self.completions = logic::complete(&text, &self.known_players(), 6);
        self.completion_index = self.completion_index.min(self.completions.len().saturating_sub(1));
    }

    /// Tab: completes directly when there is one candidate, else opens/cycles the popup.
    fn tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.completions.is_empty() {
            self.update_completions(cx);
            self.completion_index = 0;
            if self.completions.len() == 1 {
                self.accept_completion(window, cx);
            }
        } else {
            self.completion_index = (self.completion_index + 1) % self.completions.len();
        }
        cx.notify();
    }

    fn accept_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = self.completions.get(self.completion_index).cloned() {
            let line = format!("{} ", c.line);
            self.input.update(cx, |i, cx| i.set_value(line, window, cx));
        }
        self.completions.clear();
        self.completion_index = 0;
        cx.notify();
    }

    fn set_input(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| {
            i.set_value(text, window, cx);
            i.focus(window, cx);
        });
        self.completions.clear();
        cx.notify();
    }

    /// Key handling of the command input (runs before the input itself).
    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        let plain = !(m.control || m.alt || m.platform || m.shift);
        match ks.key.as_str() {
            "tab" if plain => {
                self.tab(window, cx);
                true
            }
            "up" if plain => {
                if !self.completions.is_empty() {
                    self.completion_index = self.completion_index.checked_sub(1).unwrap_or(self.completions.len() - 1);
                    cx.notify();
                } else {
                    let current = self.input.read(cx).value().to_string();
                    if let Some(prev) = self.history.older(&current) {
                        self.input.update(cx, |i, cx| i.set_value(prev, window, cx));
                    }
                }
                true
            }
            "down" if plain => {
                if !self.completions.is_empty() {
                    self.completion_index = (self.completion_index + 1) % self.completions.len();
                    cx.notify();
                } else if let Some(next) = self.history.newer() {
                    self.input.update(cx, |i, cx| i.set_value(next, window, cx));
                }
                true
            }
            "escape" if !self.completions.is_empty() => {
                self.completions.clear();
                cx.notify();
                true
            }
            "l" if m.secondary(cx) && !m.shift => {
                self.entries.clear();
                cx.notify();
                true
            }
            "r" if m.secondary(cx) && !m.shift => {
                let needle = self.input.read(cx).value().to_string();
                let found = self.history.search(&needle, self.search_at).map(|(i, e)| (i, e.to_owned()));
                if let Some((i, entry)) = found {
                    self.input.update(cx, |inp, cx| inp.set_value(entry, window, cx));
                    self.search_at = Some(i);
                }
                true
            }
            _ => false,
        }
    }

    fn seed_mock(&mut self) {
        let pairs: [(&str, &str); 10] = [
            ("21:58:02", "list"),
            ("21:58:40", "tps"),
            ("21:59:11", "say Reinício às 22h para atualizar o Cobblemon"),
            ("22:00:05", "gamemode creative Stev"),
            ("22:00:31", "whitelist list"),
            ("22:01:14", "weather clear 6000"),
            ("22:01:50", "time set day"),
            ("22:02:09", "save-all"),
            ("", ""),
            ("", ""),
        ];
        for (time, cmd) in pairs.iter().filter(|(t, _)| !t.is_empty()) {
            self.history.push(cmd);
            self.entries.push(Entry { time: (*time).into(), kind: EntryKind::Command((*cmd).into()) });
            let reply = hub::mock::rcon_reply(cmd);
            for line in reply.lines() {
                self.entries.push(Entry { time: (*time).into(), kind: EntryKind::Reply(StyledText::parse(line)) });
            }
        }
        if let Some(last) = self.entries.last_mut() {
            last.time = "22:02:11".into();
        }
        for n in ["Mari_SC", "Steve_Builder"] {
            self.left.push((n.into(), Instant::now() - Duration::from_secs(5 * 3600)));
        }
        let now = Instant::now();
        self.online_since.insert("Bruno_MC".into(), now - Duration::from_secs(72 * 60));
        self.online_since.insert("Lucas_Gamer".into(), now - Duration::from_secs(38 * 60));
        self.online_since.insert("Ana_Bia".into(), now - Duration::from_secs(12 * 60));
        self.started = Some(now - Duration::from_secs(42 * 60 + 17));
        if std::env::var("HERMES_MOCK_HUB").is_ok_and(|v| v == "complete") {
            self.players = logic::parse_player_list(&hermes_servers::strip_formatting(&hub::mock::rcon_reply("list")));
            self.left.push(("Stella_R".into(), now - Duration::from_secs(21 * 86_400)));
            self.history.push("tell StevenPlays oi");
            self.completions = logic::complete("whitelist add Ste", &self.known_players(), 6);
        }
    }
}

pub enum RconEvent {
    ConfirmStop,
}

impl gpui_kit::EventEmitter<RconEvent> for RconConsole {}

/// Resolves a host name to classify it (a name that resolves to any public address is public).
async fn resolve_scope(host: &str, port: u16) -> NetworkScope {
    let direct = NetworkScope::of_host(host);
    if direct != NetworkScope::Unresolved {
        return direct;
    }
    let lookup = tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host((host, port))).await;
    match lookup {
        Ok(Ok(addrs)) => {
            let scopes: Vec<NetworkScope> = addrs.map(|a| NetworkScope::of_ip(a.ip())).collect();
            if scopes.is_empty() || scopes.contains(&NetworkScope::Public) {
                NetworkScope::Public
            } else if scopes.iter().all(|s| *s == NetworkScope::Loopback) {
                NetworkScope::Loopback
            } else {
                NetworkScope::Private
            }
        }
        _ => NetworkScope::Unresolved,
    }
}

/// The console entity of `conn` (replacing another connection's console).
fn console(
    app: &mut HermesApp,
    conn: ConnectionId,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> Entity<RconConsole> {
    let st = super::ui(app, window, cx);
    if let Some(r) = st.read(cx).rcon.clone()
        && r.read(cx).conn == conn
    {
        return r;
    }
    if let Some(old) = st.read(cx).rcon.clone() {
        old.update(cx, |o, cx| o.close(cx));
    }
    let entity = cx.new(|cx| RconConsole::new(conn, window, cx));
    let sub = cx.subscribe(&entity, |this: &mut HermesApp, _, ev: &RconEvent, cx| match ev {
        RconEvent::ConfirmStop => {
            if let Some(st) = super::hub_ui(this, cx) {
                st.update(cx, |s, cx| {
                    s.dialog = Some(Dialog::StopRcon);
                    cx.notify();
                });
            }
        }
    });
    let obs = cx.observe(&entity, |_, _, cx| cx.notify());
    st.update(cx, |s, cx| {
        s.rcon = Some(entity.clone());
        s.rcon_subs = vec![sub, obs];
        cx.notify();
    });
    entity.update(cx, |r, cx| r.connect(cx));
    entity
}

/// "Connect" after the public-address confirmation.
pub fn connect_now(app: &mut HermesApp, conn: ConnectionId, window: &mut Window, cx: &mut Context<HermesApp>) {
    let r = console(app, conn, window, cx);
    r.update(cx, |r, cx| r.connect(cx));
}

/// Confirmed `stop`.
pub fn send_stop(app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) {
    let Some(r) = super::hub_ui(app, cx).and_then(|s| s.read(cx).rcon.clone()) else { return };
    r.update(cx, |r, cx| r.send("stop".into(), true, cx));
}

fn tone_color(tone: ConsoleTone, c: &Palette) -> gpui_kit::Hsla {
    match tone {
        ConsoleTone::Default => c.text,
        ConsoleTone::Success => c.success,
        ConsoleTone::Danger => c.danger,
        ConsoleTone::Warning => c.warning,
        ConsoleTone::Accent => c.accent,
        ConsoleTone::Muted => c.muted,
    }
}

/// Styled spans as GPUI text (theme colours, bold/italic/underline).
pub fn styled_text(text: &StyledText, base: gpui_kit::Hsla, c: &Palette) -> AnyElement {
    div().child(styled_runs(text, base, c)).into_any_element()
}

/// Styled spans as one inline text element: wraps (or truncates, under `truncate()`) like plain
/// text. Server colours go through the theme ([`logic::tone_of`]); `base` is the default colour.
pub fn styled_runs(text: &StyledText, base: gpui_kit::Hsla, c: &Palette) -> gpui_kit::StyledText {
    let mut s = String::new();
    let mut highlights = Vec::with_capacity(text.spans.len());
    for span in &text.spans {
        let start = s.len();
        s.push_str(&span.text.replace('\t', "    "));
        let st = span.style;
        let tone = logic::tone_of(st.color);
        let color = if st.obfuscated {
            c.subtle
        } else if tone == ConsoleTone::Default {
            base
        } else {
            tone_color(tone, c)
        };
        highlights.push((
            start..s.len(),
            gpui_kit::HighlightStyle {
                color: Some(color),
                font_weight: st.bold.then_some(FontWeight::SEMIBOLD),
                font_style: st.italic.then_some(gpui_kit::FontStyle::Italic),
                underline: st.underlined.then(|| gpui_kit::UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: st
                    .strikethrough
                    .then(|| gpui_kit::StrikethroughStyle { thickness: px(1.), color: Some(color) }),
                ..Default::default()
            },
        ));
    }
    gpui_kit::StyledText::new(s).with_highlights(highlights)
}

pub fn render(
    app: &mut HermesApp,
    conn_id: ConnectionId,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let model = HubModel::get(cx);
    let Some(conn) = model.read(cx).connection(conn_id).cloned() else {
        if !model.read(cx).loaded || model.read(cx).connections.is_empty() && !model.read(cx).mock {
            return div().into_any_element();
        }
        return crate::ui::widgets::placeholder_page("hub-title", cx);
    };
    let ConnectionTarget::Rcon { host, port } = conn.target.clone() else { return div().into_any_element() };
    let r = console(app, conn_id, window, cx);
    let state = r.read(cx).state.clone();
    let scope = NetworkScope::of_host(&host);
    let address = format!("{host}:{port}");

    // Header.
    let (status_text, status_color): (SharedString, _) = match &state {
        RconState::Connected { latency_ms } => {
            (ta(cx, "hub-connected-ms", crate::args![("ms", *latency_ms as i64)]), c.success)
        }
        RconState::Connecting => (t(cx, "hub-connecting"), c.warning),
        RconState::NeedsConfirm(_) => (t(cx, "hub-awaiting-confirmation"), c.warning),
        RconState::Failed { .. } => (t(cx, "hub-connection-failed"), c.danger),
        RconState::Idle => (t(cx, "hub-disconnected"), c.muted),
    };
    let status = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(status_color)
        .child(if matches!(state, RconState::Failed { .. }) {
            icon(IconName::CircleX, 14., c.danger).into_any_element()
        } else {
            super::dot(status_color).into_any_element()
        })
        .child(status_text)
        .into_any_element();
    let mut chips = vec![
        meta_chip(Some(IconName::SquareTerminal), "RCON", c.muted, &c),
        meta_chip(None, address.clone(), c.muted, &c),
        if scope.is_local() {
            meta_chip(Some(IconName::House), t(cx, "hub-scope-local"), c.muted, &c)
        } else {
            meta_chip(Some(IconName::LockOpen), t(cx, "hub-scope-public-short"), c.warning, &c)
        },
    ];
    if let (RconState::Connected { .. }, Some(started)) = (&state, r.read(cx).started) {
        let secs = started.elapsed().as_secs();
        chips.push(meta_chip(
            Some(IconName::Clock),
            ta(
                cx,
                "hub-session",
                crate::args![("time", format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60))],
            ),
            c.muted,
            &c,
        ));
    }
    let connected = matches!(state, RconState::Connected { .. });
    let r_dis = r.clone();
    let r_con = r.clone();
    let mut actions = div().flex().items_center().gap(px(8.));
    if matches!(state, RconState::Failed { .. }) {
        actions = actions.child(btn(
            "hub-rcon-edit",
            ButtonKind::Secondary,
            Some(IconName::Pencil),
            t(cx, "hub-edit-connection"),
            cx,
            move |this, w, cx| super::open_edit_dialog(this, conn_id, w, cx),
        ));
    } else {
        actions = actions.child(btn(
            "hub-rcon-edit",
            ButtonKind::Ghost,
            Some(IconName::Pencil),
            t(cx, "action-edit"),
            cx,
            move |this, w, cx| super::open_edit_dialog(this, conn_id, w, cx),
        ));
        actions = if connected {
            actions.child(btn(
                "hub-rcon-disconnect",
                ButtonKind::Secondary,
                Some(IconName::Unplug),
                t(cx, "hub-disconnect"),
                cx,
                move |_, _, cx| r_dis.update(cx, |r, cx| r.close(cx)),
            ))
        } else {
            actions.child(btn(
                "hub-rcon-connect",
                ButtonKind::Secondary,
                Some(IconName::Plug),
                t(cx, "hub-connect"),
                cx,
                move |_, _, cx| r_con.update(cx, |r, cx| r.connect(cx)),
            ))
        };
        if connected {
            actions = actions.child(danger_outline(
                "hub-rcon-stop",
                IconName::Power,
                t(cx, "hub-stop-server"),
                cx,
                |this, w, cx| {
                    if super::dialog::confirm_enabled(cx) {
                        super::dialog::ask(this, Dialog::StopRcon, w, cx);
                    } else {
                        send_stop(this, w, cx);
                    }
                },
            ));
        }
    }
    actions = actions.child(more_menu(conn_id, cx));
    let header = super::page_header(
        tile(IconName::SquareTerminal, 44., c.muted, c.surface2),
        conn.name.clone().into(),
        status,
        chips.into_iter().map(IntoElement::into_any_element).collect(),
        actions.into_any_element(),
        &c,
    )
    .border_b_1()
    .border_color(c.border);

    let body: AnyElement = match &state {
        RconState::Failed { error, attempts, at } => failure(r.clone(), error, *attempts, at, &address, scope, cx),
        RconState::NeedsConfirm(scope) => needs_confirm(conn_id, *scope, &address, cx),
        _ => console_body(&r, connected, window, cx),
    };
    div().flex().flex_col().size_full().child(header).child(body).into_any_element()
}

/// Danger-outlined button ("Stop server", "Kill").
pub fn danger_outline(
    id: &'static str,
    glyph: IconName,
    label: SharedString,
    cx: &mut Context<HermesApp>,
    f: impl Fn(&mut HermesApp, &mut Window, &mut Context<HermesApp>) + 'static,
) -> AnyElement {
    let c = colors(cx);
    activatable(
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(34.))
            .px(px(14.))
            .rounded(px(8.))
            .bg(c.danger_soft)
            .border_1()
            .border_color(c.danger.opacity(0.7))
            .text_color(c.danger)
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .hover(move |s| s.bg(c.danger.opacity(0.2)))
            .child(icon(glyph, 15., c.danger))
            .child(label),
        cx,
        f,
    )
    .into_any_element()
}

fn more_menu(conn: ConnectionId, cx: &mut Context<HermesApp>) -> AnyElement {
    crate::ui::widgets::icon_button("hub-rcon-more", IconName::Ellipsis, 34., false, cx)
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let entries = vec![
                    crate::ui::menu::MenuEntry::item(IconName::ArrowLeft, t(cx, "hub-back-to-hub"), |this, _, cx| {
                        this.navigate(Route::ServerHub(super::HubRoute::Home), cx)
                    }),
                    crate::ui::menu::MenuEntry::Separator,
                    crate::ui::menu::MenuEntry::item(
                        IconName::Trash,
                        t(cx, "hub-delete-connection"),
                        move |this, w, cx| super::dialog::ask(this, Dialog::DeleteConnection(conn), w, cx),
                    )
                    .danger(),
                ];
                this.open_menu(ev.position, entries, cx);
            }),
        )
        .into_any_element()
}

fn chip_button(
    id: &'static str,
    glyph: IconName,
    label: SharedString,
    hint: &'static str,
    cx: &mut Context<HermesApp>,
    f: impl Fn(&mut HermesApp, &mut Window, &mut Context<HermesApp>) + 'static,
) -> AnyElement {
    let c = colors(cx);
    activatable(
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(30.))
            .px(px(9.))
            .rounded(px(7.))
            .text_size(px(12.5))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .cursor_pointer()
            .hover(move |s| s.bg(c.surface2))
            .child(icon(glyph, 14., c.muted))
            .child(div().font_weight(FontWeight::MEDIUM).child(label))
            .child(div().text_size(px(11.)).text_color(c.subtle).child(hint)),
        cx,
        f,
    )
    .into_any_element()
}

fn console_body(
    r: &Entity<RconConsole>,
    connected: bool,
    _window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let send = |cmd: &'static str| {
        let r = r.clone();
        move |_: &mut HermesApp, _: &mut Window, cx: &mut Context<HermesApp>| {
            r.update(cx, |r, cx| r.send(cmd.into(), true, cx))
        }
    };
    let prefill = |text: &'static str| {
        let r = r.clone();
        move |_: &mut HermesApp, w: &mut Window, cx: &mut Context<HermesApp>| {
            r.update(cx, |r, cx| r.set_input(text.into(), w, cx))
        }
    };
    let chips = div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .child(chip_button("hub-q-list", IconName::Users, t(cx, "hub-quick-players"), "list", cx, send("list")))
        .child(chip_button("hub-q-say", IconName::Megaphone, t(cx, "hub-quick-say"), "say", cx, prefill("say ")))
        .child(chip_button(
            "hub-q-whitelist",
            IconName::ListChecks,
            t(cx, "hub-quick-whitelist"),
            "whitelist",
            cx,
            send("whitelist list"),
        ))
        .child(chip_button(
            "hub-q-weather",
            IconName::CloudSun,
            t(cx, "hub-quick-weather"),
            "weather",
            cx,
            prefill("weather clear"),
        ))
        .child(chip_button(
            "hub-q-time",
            IconName::SunMoon,
            t(cx, "hub-quick-time"),
            "time",
            cx,
            prefill("time set day"),
        ))
        .child(chip_button("hub-q-save", IconName::Save, t(cx, "hub-quick-save"), "save-all", cx, send("save-all")));

    let (entries, scroll, completions, sel, history_len) = {
        let s = r.read(cx);
        (s.entries.clone(), s.scroll.clone(), s.completions.clone(), s.completion_index, s.history.len())
    };
    let rows = entries.iter().enumerate().map(|(i, e)| {
        let content: AnyElement = match &e.kind {
            EntryKind::Command(cmd) => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().text_color(c.accent).child("›"))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(cmd.clone()))
                .into_any_element(),
            EntryKind::Reply(text) => styled_text(text, c.text, &c),
            EntryKind::Error(m) => div().text_color(c.danger).child(cx.global::<I18n>().message(m)).into_any_element(),
            EntryKind::Info(m) => div().text_color(c.muted).child(cx.global::<I18n>().message(m)).into_any_element(),
        };
        div()
            .id(("hub-rcon-line", i))
            .flex()
            .items_start()
            .gap(px(12.))
            .py(px(2.))
            .child(div().flex_none().w(px(62.)).whitespace_nowrap().text_color(c.subtle).child(e.time.clone()))
            .child(div().flex_1().min_w_0().child(content))
    });
    let log = div()
        .id("hub-rcon-log")
        .flex()
        .flex_col()
        .p(px(16.))
        .text_size(px(12.5))
        .children(rows)
        .track_scroll(&scroll)
        .overflow_y_scroll();
    let popup = (!completions.is_empty()).then(|| completion_popup(r, &completions, sel, cx));
    let console_card = div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .rounded(px(12.))
        .bg(c.rail)
        .border_1()
        .border_color(c.border)
        .overflow_hidden()
        .child(log)
        .when_some(popup, |d, p| d.child(p));

    let input = r.read(cx).input.clone();
    let r_key = r.clone();
    let input_row = div()
        .id("hub-rcon-input")
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(44.))
        .px(px(14.))
        .rounded(px(10.))
        .bg(c.surface)
        .border_1()
        .border_color(if connected { c.accent } else { c.border })
        .child(div().text_color(c.accent).font_weight(FontWeight::BOLD).child("›"))
        .child(div().flex_1().child(Input::new(&input).appearance(false).disabled(!connected)))
        .child(keycap("Tab", &c))
        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-complete")))
        .child(keycap("Enter", &c))
        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-send")))
        .capture_key_down(cx.listener(move |_, ev: &KeyDownEvent, w, cx| {
            if r_key.update(cx, |r, cx| r.on_key(ev, w, cx)) {
                cx.stop_propagation();
            }
        }));
    let hints = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(c.muted)
        .child(keycap("↑", &c))
        .child(keycap("↓", &c))
        .child(ta(cx, "hub-hint-history", crate::args![("count", history_len as i64)]))
        .child(div().w(px(10.)))
        .child(keycap("Ctrl R", &c))
        .child(t(cx, "hub-hint-search"))
        .child(div().w(px(10.)))
        .child(keycap("Ctrl L", &c))
        .child(t(cx, "hub-hint-clear"))
        .child(div().w(px(10.)))
        .child(icon(IconName::Palette, 13., c.muted))
        .child(t(cx, "hub-hint-colors"));

    div()
        .flex()
        .flex_1()
        .min_h_0()
        .gap(px(16.))
        .px(px(28.))
        .py(px(16.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(10.))
                .child(chips)
                .child(console_card)
                .child(input_row)
                .child(hints),
        )
        .child(players_panel(r, cx))
        .into_any_element()
}

fn completion_popup(
    r: &Entity<RconConsole>,
    items: &[Completion],
    sel: usize,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let title = t(cx, "hub-completions-title");
    let rows: Vec<AnyElement> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let active = i == sel;
            let r = r.clone();
            activatable(
                div()
                    .id(("hub-completion", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(32.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .cursor_pointer()
                    .when(active, |d| d.bg(c.accent_soft))
                    .hover(move |s| s.bg(c.surface2))
                    .child(icon(
                        if item.player { IconName::User } else { IconName::SquareTerminal },
                        14.,
                        if active { c.accent } else { c.muted },
                    ))
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(item.word.clone()))
                    .when(active, |d| d.child(keycap("Tab", &c))),
                cx,
                move |_, w, cx| {
                    r.update(cx, |r, cx| {
                        r.completion_index = i;
                        r.accept_completion(w, cx);
                    })
                },
            )
            .into_any_element()
        })
        .collect();
    div()
        .id("hub-completions")
        .absolute()
        .left(px(16.))
        .bottom(px(10.))
        .w(px(420.))
        .p(px(4.))
        .rounded(px(10.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border_strong)
        .shadow_lg()
        .occlude()
        .child(div().px(px(10.)).py(px(6.)).text_size(px(11.)).text_color(c.subtle).child(title))
        .children(rows)
        .into_any_element()
}

fn players_panel(r: &Entity<RconConsole>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (players, left, since) = {
        let s = r.read(cx);
        (s.players.clone(), s.left.clone(), s.online_since.clone())
    };
    let count = players.as_ref().map(|p| format!("{}/{}", p.online, p.max)).unwrap_or_else(|| "—".into());
    let r_refresh = r.clone();
    let head = |name: &str, cx: &mut Context<HermesApp>| {
        let hash = name.bytes().fold(0u128, |h, b| h.wrapping_mul(31).wrapping_add(u128::from(b)));
        crate::ui::account_switcher::account_head(None, uuid::Uuid::from_u128(hash), 32., cx)
    };
    let online_rows: Vec<AnyElement> = players
        .as_ref()
        .map(|p| p.names.clone())
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let mins = since.get(&name).map(|t| t.elapsed().as_secs() / 60).unwrap_or(0);
            let detail = super::uptime_label(mins * 60_000, cx);
            let (r1, r2, r3) = (r.clone(), r.clone(), r.clone());
            let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
            div()
                .id(("hub-player", i))
                .group("player-row")
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(48.))
                .px(px(10.))
                .rounded(px(8.))
                .hover(move |s| s.bg(c.surface2))
                .child(div().flex_none().size(px(32.)).rounded(px(5.)).overflow_hidden().child(head(&name, cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(name.clone()))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(detail)),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(2.))
                        .invisible()
                        .group_hover("player-row", |s| s.visible())
                        .child(super::icon_btn(
                            ("hub-player-msg", i),
                            IconName::MessageSquare,
                            t(cx, "hub-player-message"),
                            cx,
                            move |_, w, cx| {
                                let n = n1.clone();
                                r1.update(cx, |r, cx| r.set_input(format!("msg {n} "), w, cx))
                            },
                        ))
                        .child(super::icon_btn(
                            ("hub-player-kick", i),
                            IconName::UserX,
                            t(cx, "hub-player-kick"),
                            cx,
                            move |_, w, cx| {
                                let n = n2.clone();
                                r2.update(cx, |r, cx| r.set_input(format!("kick {n} "), w, cx))
                            },
                        ))
                        .child(super::icon_btn(
                            ("hub-player-ban", i),
                            IconName::Ban,
                            t(cx, "hub-player-ban"),
                            cx,
                            move |_, w, cx| {
                                let n = n3.clone();
                                r3.update(cx, |r, cx| r.set_input(format!("ban {n} "), w, cx))
                            },
                        )),
                )
                .into_any_element()
        })
        .collect();
    let left_rows: Vec<AnyElement> = left
        .iter()
        .map(|(name, at)| {
            let ago = super::ago(time::OffsetDateTime::now_utc().unix_timestamp() - at.elapsed().as_secs() as i64, cx);
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(46.))
                .px(px(10.))
                .opacity(0.7)
                .child(div().flex_none().size(px(32.)).rounded(px(5.)).overflow_hidden().child(head(name, cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().text_color(c.muted).truncate().child(name.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .text_size(px(12.))
                                .text_color(c.subtle)
                                .child(super::dot(c.subtle).size(px(5.)))
                                .child(ta(cx, "hub-player-offline", crate::args![("when", ago.to_string())])),
                        ),
                )
                .into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(290.))
        .rounded(px(12.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(56.))
                .px(px(16.))
                .border_b_1()
                .border_color(c.border)
                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "hub-players")))
                .child(div().text_color(c.muted).child(count))
                .child(div().flex_1())
                .child(super::icon_btn(
                    "hub-players-refresh",
                    IconName::RefreshCw,
                    t(cx, "hub-refresh"),
                    cx,
                    move |_, _, cx| r_refresh.update(cx, |r, cx| r.refresh_players(cx)),
                )),
        )
        .child(
            div()
                .id("hub-players-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .p(px(6.))
                .children(online_rows)
                .when(!left_rows.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(10.))
                            .pt(px(12.))
                            .pb(px(4.))
                            .child(
                                div()
                                    .flex_1()
                                    .child(crate::ui::widgets::section_label(t(cx, "hub-players-recent"), &c)),
                            )
                            .child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "hub-offline"))),
                    )
                    .children(left_rows)
                })
                .overflow_y_scrollbar(),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .p(px(14.))
                .border_t_1()
                .border_color(c.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon(IconName::ListChecks, 14., c.success))
                        .child(div().font_weight(FontWeight::MEDIUM).child(t(cx, "hub-players-auto"))),
                )
                .child(div().text_size(px(11.)).text_color(c.muted).child(t(cx, "hub-players-note"))),
        )
        .into_any_element()
}

fn needs_confirm(conn: ConnectionId, scope: NetworkScope, address: &str, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let _ = scope;
    let card = crate::ui::kit::card(&c)
        .w(px(620.))
        .p(px(24.))
        .gap(px(14.))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(14.))
                .child(tile(IconName::LockOpen, 44., c.warning, c.warning_soft).rounded(px(22.)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(17.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t(cx, "hub-public-rcon-title")),
                        )
                        .child(div().text_color(c.muted).child(ta(
                            cx,
                            "hub-public-rcon-text",
                            crate::args![("address", address.to_owned())],
                        ))),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(10.))
                .child(btn(
                    "hub-rcon-confirm",
                    ButtonKind::Primary,
                    Some(IconName::Unplug),
                    t(cx, "hub-public-rcon-continue"),
                    cx,
                    move |this, w, cx| super::dialog::ask(this, Dialog::PublicRcon(conn), w, cx),
                ))
                .child(btn(
                    "hub-rcon-confirm-edit",
                    ButtonKind::Secondary,
                    Some(IconName::Pencil),
                    t(cx, "hub-edit-connection"),
                    cx,
                    move |this, w, cx| super::open_edit_dialog(this, conn, w, cx),
                )),
        );
    div().flex().flex_1().justify_center().pt(px(80.)).child(card).into_any_element()
}

fn failure(
    r: Entity<RconConsole>,
    error: &HubError,
    attempts: u32,
    at: &str,
    address: &str,
    scope: NetworkScope,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let (title_id, steps): (&str, Vec<(&str, &str)>) = match error.kind {
        FailKind::Timeout | FailKind::Unreachable => (
            "hub-fail-timeout-title",
            vec![
                ("hub-check-running", "hub-check-running-desc"),
                ("hub-check-rcon", "hub-check-rcon-desc"),
                ("hub-check-firewall", "hub-check-firewall-desc"),
            ],
        ),
        FailKind::Refused => (
            "hub-fail-refused-title",
            vec![("hub-check-rcon", "hub-check-rcon-desc"), ("hub-check-port", "hub-check-port-desc")],
        ),
        FailKind::Auth => ("hub-fail-auth-title", vec![("hub-check-password", "hub-check-password-desc")]),
        FailKind::MissingSecret => ("hub-fail-secret-title", vec![("hub-check-password", "hub-check-password-desc")]),
        FailKind::Other => ("hub-fail-other-title", vec![("hub-check-running", "hub-check-running-desc")]),
    };
    let port = address.rsplit(':').next().unwrap_or("25575").to_owned();
    let step_rows: Vec<AnyElement> = steps
        .iter()
        .enumerate()
        .map(|(i, (title, desc))| {
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .px(px(14.))
                .py(px(12.))
                .when(i > 0, |d| d.border_t_1().border_color(c.border))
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
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                            cx,
                            title,
                            crate::args![("port", port.clone())],
                        )))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(ta(
                            cx,
                            desc,
                            crate::args![("port", port.clone())],
                        ))),
                )
                .into_any_element()
        })
        .collect();
    let technical = format!("{} · {attempts}× · {at}", error.technical);
    let tech_copy = technical.clone();
    let r_retry = r.clone();
    let r_auto = r.clone();
    let (retry_in, auto) = {
        let s = r.read(cx);
        (s.retry_at.map(|t| t.saturating_duration_since(Instant::now()).as_secs()), s.auto_retry)
    };
    let conn = r.read(cx).conn;
    let _ = scope;
    let card = crate::ui::kit::card(&c)
        .w(px(620.))
        .p(px(24.))
        .gap(px(16.))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(14.))
                .child(tile(IconName::Unplug, 44., c.danger, c.danger_soft).rounded(px(22.)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(4.))
                        .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, title_id)))
                        .child(div().text_color(c.muted).child(if error.kind == FailKind::Timeout {
                            ta(cx, "hub-fail-timeout-desc", crate::args![("address", address.to_owned())])
                        } else {
                            super::error_text(error, cx)
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(px(10.))
                .border_1()
                .border_color(c.border)
                .bg(c.bg)
                .overflow_hidden()
                .child(
                    div()
                        .px(px(14.))
                        .py(px(10.))
                        .border_b_1()
                        .border_color(c.border)
                        .child(super::col_head(t(cx, "hub-what-to-check"), &c)),
                )
                .children(step_rows),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(34.))
                .px(px(12.))
                .rounded(px(8.))
                .bg(c.bg)
                .border_1()
                .border_color(c.border)
                .text_size(px(12.))
                .child(icon(IconName::ChevronDown, 13., c.muted))
                .child(div().font_weight(FontWeight::MEDIUM).child(t(cx, "hub-technical-details")))
                .child(div().flex_1().truncate().text_color(c.subtle).child(technical))
                .child(super::icon_btn("hub-copy-tech", IconName::Copy, t(cx, "hub-copy"), cx, move |_, _, cx| {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(tech_copy.clone()))
                })),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(btn(
                    "hub-retry",
                    ButtonKind::Primary,
                    Some(IconName::RefreshCw),
                    t(cx, "hub-retry"),
                    cx,
                    move |_, _, cx| r_retry.update(cx, |r, cx| r.connect(cx)),
                ))
                .child(btn(
                    "hub-fail-edit",
                    ButtonKind::Secondary,
                    Some(IconName::Pencil),
                    t(cx, "hub-edit-connection"),
                    cx,
                    move |this, w, cx| super::open_edit_dialog(this, conn, w, cx),
                ))
                .child(btn(
                    "hub-fail-help",
                    ButtonKind::Ghost,
                    Some(IconName::BookOpen),
                    t(cx, "hub-help-rcon-short"),
                    cx,
                    |_, _, cx| cx.open_url("https://minecraft.wiki/w/RCON"),
                )),
        );
    let auto_line = retry_in.filter(|_| auto).map(|secs| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(c.subtle)
            .child(icon(IconName::Timer, 13., c.subtle))
            .child(ta(cx, "hub-auto-retry", crate::args![("seconds", secs as i64)]))
            .child("·")
            .child(activatable(
                div().id("hub-auto-retry-off").text_color(c.accent).cursor_pointer().child(t(cx, "hub-disable")),
                cx,
                move |_, _, cx| {
                    r_auto.update(cx, |r, cx| {
                        r.auto_retry = false;
                        r.retry_at = None;
                        cx.notify();
                    })
                },
            ))
    });
    div()
        .flex()
        .flex_col()
        .flex_1()
        .items_center()
        .gap(px(14.))
        .pt(px(60.))
        .child(card)
        .when_some(auto_line, |d, l| d.child(l))
        .into_any_element()
}
