//! Panel server page (frames 22, 31, 33): header with power buttons, tab strip, and the Console
//! tab (live websocket log, command input, resource sparklines from `stats` events, uptime).

use std::future::Future;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, div, px,
};
use hermes_servers::panel::{ConsoleEvent, ConsoleSender, PowerSignal, PowerState, Server, ServerId};
use hermes_servers::text::StyledText;
use hermes_servers::{ConnectionId, ConnectionTarget, PanelClient, PanelError};

use super::{Dialog, HubRoute, PanelTab, btn, btn_disabled, meta_chip, tile};
use crate::app::{HermesApp, Route};
use crate::i18n::{I18n, t, ta};
use crate::services::server_hub::logic::{self, ClassifiedLine, CommandHistory, LineLevel, RateMeter, Series};
use crate::services::server_hub::{self as hub, HubError, HubModel, PingInfo};
use crate::theme::colors;
use crate::ui::kit::activatable;
use crate::ui::widgets::{ButtonKind, icon, keycap};

const MAX_LINES: usize = 3000;
const SAMPLES: usize = 40;

/// Loading state of a tab's data.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(HubError),
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Connecting,
    Ready,
    Failed(HubError),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Live {
    Waiting,
    Live,
    Reconnecting(u32),
    Closed,
}

#[derive(Debug, Clone)]
pub struct PanelLine {
    pub time: String,
    pub level: LineLevel,
    pub text: StyledText,
    plain: String,
}

impl PanelLine {
    fn from_raw(raw: &str) -> Self {
        let styled = StyledText::parse(raw);
        let plain = styled.plain();
        let ClassifiedLine { time, level, .. } = logic::classify_line(&plain);
        // Drop the `[time LEVEL]:` prefix from the styled text (it is shown in its own columns).
        let text = match time.as_ref() {
            Some(_) => {
                let cut = plain.find("]:").map(|i| i + 2).filter(|i| *i < plain.len());
                match cut {
                    Some(i) => strip_prefix_chars(&styled, plain[..i].chars().count()),
                    None => styled,
                }
            }
            None => styled,
        };
        Self { time: time.unwrap_or_else(super::clock_now), level, plain: text.plain(), text }
    }

    fn command(cmd: &str) -> Self {
        let text = StyledText::parse(&format!("> {cmd}"));
        Self { time: super::clock_now(), level: LineLevel::Command, plain: text.plain(), text }
    }

    fn panel(msg: String) -> Self {
        let text = StyledText::parse(&msg);
        Self { time: super::clock_now(), level: LineLevel::Panel, plain: text.plain(), text }
    }
}

/// Removes the first `n` characters of a styled text (and leading spaces after them).
fn strip_prefix_chars(t: &StyledText, mut n: usize) -> StyledText {
    let mut spans = Vec::new();
    let mut trimming = true;
    for s in &t.spans {
        let count = s.text.chars().count();
        if n >= count {
            n -= count;
            continue;
        }
        let mut text: String = s.text.chars().skip(n).collect();
        n = 0;
        if trimming {
            text = text.trim_start().to_owned();
            if text.is_empty() {
                continue;
            }
            trimming = false;
        }
        spans.push(hermes_servers::text::Span { text, style: s.style });
    }
    StyledText { spans }
}

pub struct PanelPage {
    pub conn: ConnectionId,
    pub server_id: String,
    pub client: Option<PanelClient>,
    pub server: Option<Server>,
    pub ping: Option<PingInfo>,
    pub phase: Phase,
    pub steps: [Step; 4],
    pub step_detail: [Option<String>; 4],
    step_started: Instant,
    pub live: Live,
    pub power: PowerState,
    pub lines: Vec<PanelLine>,
    pub paused: bool,
    pub level_filter: Option<LineLevel>,
    pub log_filter: Entity<InputState>,
    pub input: Entity<InputState>,
    pub history: CommandHistory,
    pub cpu: Series,
    pub mem: Series,
    pub net: Series,
    pub cpu_peak: f32,
    pub mem_bytes: u64,
    pub mem_limit: u64,
    pub disk_bytes: u64,
    pub rx_rate: f64,
    pub tx_rate: f64,
    rx: RateMeter,
    tx: RateMeter,
    pub uptime_ms: u64,
    uptime_at: Instant,
    pub scroll: ScrollHandle,
    sender: Option<ConsoleSender>,
    pump: Option<Task<()>>,
    connect_task: Option<Task<()>>,
    pub tasks: Vec<Task<()>>,
    pub files: super::files::FilesState,
    pub data: super::tabs::TabsData,
    epoch: Instant,
    _subs: Vec<Subscription>,
}

impl PanelPage {
    pub fn new(conn: ConnectionId, server_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let log_filter = cx.new(|cx| InputState::new(window, cx));
        let input = cx.new(|cx| InputState::new(window, cx));
        let (ph1, ph2) = (t(cx, "hub-log-filter"), t(cx, "hub-command-placeholder"));
        log_filter.update(cx, |i, cx| i.set_placeholder(ph1, window, cx));
        input.update(cx, |i, cx| i.set_placeholder(ph2, window, cx));
        let subs = vec![
            cx.subscribe(&log_filter, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&input, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.submit(window, cx);
                }
            }),
        ];
        let files = super::files::FilesState::new(window, cx);
        let data = super::tabs::TabsData::new(window, cx);
        Self {
            conn,
            server_id,
            client: None,
            server: None,
            ping: None,
            phase: Phase::Connecting,
            steps: [Step::Pending; 4],
            step_detail: Default::default(),
            step_started: Instant::now(),
            live: Live::Waiting,
            power: PowerState::Unknown,
            lines: Vec::new(),
            paused: false,
            level_filter: None,
            log_filter,
            input,
            history: CommandHistory::default(),
            cpu: Series::new(SAMPLES),
            mem: Series::new(SAMPLES),
            net: Series::new(SAMPLES),
            cpu_peak: 0.,
            mem_bytes: 0,
            mem_limit: 0,
            disk_bytes: 0,
            rx_rate: 0.,
            tx_rate: 0.,
            rx: RateMeter::default(),
            tx: RateMeter::default(),
            uptime_ms: 0,
            uptime_at: Instant::now(),
            scroll: ScrollHandle::new(),
            sender: None,
            pump: None,
            connect_task: None,
            tasks: Vec::new(),
            files,
            data,
            epoch: Instant::now(),
            _subs: subs,
        }
    }

    pub fn mock(cx: &App) -> bool {
        crate::services::Services::get(cx).mock
    }

    pub fn id(&self) -> Option<ServerId> {
        ServerId::new(self.server_id.clone()).ok()
    }

    /// Closes the console socket and every pending request.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.sender.take() {
            crate::rt::spawn(cx, async move { s.close().await }).detach();
        }
        self.pump = None;
        self.connect_task = None;
        self.tasks.clear();
        self.live = Live::Closed;
    }

    /// Runs a panel request on tokio and applies the result on the UI thread.
    pub fn request<T, F, Fut>(
        &mut self,
        cx: &mut Context<Self>,
        f: F,
        apply: impl FnOnce(&mut Self, Result<T, HubError>, &mut Context<Self>) + 'static,
    ) where
        F: FnOnce(PanelClient, ServerId) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, PanelError>> + Send + 'static,
        T: Send + 'static,
    {
        let (Some(client), Some(id)) = (self.client.clone(), self.id()) else {
            apply(self, Err(HubError::internal("not connected")), cx);
            return;
        };
        let task = crate::rt::spawn(cx, async move { f(client, id).await });
        self.tasks.retain(|t| !t.is_ready());
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = match task.await {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(HubError::from(&e)),
                Err(e) => Err(HubError::internal(e)),
            };
            let _ = this.update(cx, |s, cx| {
                apply(s, r, cx);
                cx.notify();
            });
        }));
    }

    /// Connects: panel reachable, key accepted, live console, resources (frame 31's steps).
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Connecting;
        self.steps = [Step::Running, Step::Pending, Step::Pending, Step::Pending];
        self.step_started = Instant::now();
        let model = HubModel::get(cx);
        let host =
            model.read(cx).connection(self.conn).map(|c| super::home::target_label(&c.target)).unwrap_or_default();
        self.step_detail = [Some(host), None, None, None];
        if let Some(vm) = model.read(cx).panel_server(self.conn, &self.server_id).cloned() {
            self.server = Some(vm.server.clone());
            self.ping = vm.ping.clone();
            self.power = vm.state();
        }
        if Self::mock(cx) {
            self.connect_mock(cx);
            return;
        }
        let client_task = model.update(cx, |h, cx| h.panel_client(self.conn, cx));
        let id = self.id();
        let tokio = crate::rt::Tokio::handle(cx);
        self.connect_task = Some(cx.spawn(async move |this, cx| {
            let fail = |e: HubError, step: usize| {
                move |s: &mut PanelPage, cx: &mut Context<PanelPage>| {
                    s.steps[step] = Step::Failed;
                    s.phase = Phase::Failed(e);
                    cx.notify();
                }
            };
            let client = match client_task.await {
                Ok(c) => c,
                Err(e) => {
                    let _ = this.update(cx, fail(e, 0));
                    return;
                }
            };
            let Some(id) = id else {
                let _ = this.update(cx, fail(HubError::internal("invalid server id"), 0));
                return;
            };
            // 1. Panel reachable (server details).
            let started = Instant::now();
            let (c1, i1) = (client.clone(), id.clone());
            let server = tokio.spawn(async move { c1.server(&i1).await }).await;
            let server = match server {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    let step = if matches!(e, PanelError::Unauthorized | PanelError::Forbidden) { 1 } else { 0 };
                    let _ = this.update(cx, fail((&e).into(), step));
                    return;
                }
                Err(e) => {
                    let _ = this.update(cx, fail(HubError::internal(e), 0));
                    return;
                }
            };
            let ms = started.elapsed().as_millis();
            let _ = this.update(cx, |s, cx| {
                s.client = Some(client.clone());
                s.server = Some(server);
                s.steps[0] = Step::Done;
                if let Some(d) = &mut s.step_detail[0] {
                    d.push_str(&format!(" · {ms} ms"));
                }
                s.steps[1] = Step::Running;
                cx.notify();
            });
            // 2. Key accepted (account).
            let c2 = client.clone();
            let account = tokio.spawn(async move { c2.account().await }).await;
            match account {
                Ok(Ok(a)) => {
                    let _ = this.update(cx, |s, cx| {
                        s.steps[1] = Step::Done;
                        s.step_detail[1] = Some(a.username);
                        s.steps[2] = Step::Running;
                        s.step_started = Instant::now();
                        cx.notify();
                    });
                }
                Ok(Err(e)) => {
                    let _ = this.update(cx, fail((&e).into(), 1));
                    return;
                }
                Err(e) => {
                    let _ = this.update(cx, fail(HubError::internal(e), 1));
                    return;
                }
            }
            // 3. Live console.
            let (c3, i3) = (client.clone(), id.clone());
            let console = tokio.spawn(async move { c3.open_console(&i3).await }).await;
            let handle = match console {
                Ok(Ok(h)) => h,
                Ok(Err(e)) => {
                    let _ = this.update(cx, fail((&e).into(), 2));
                    return;
                }
                Err(e) => {
                    let _ = this.update(cx, fail(HubError::internal(e), 2));
                    return;
                }
            };
            let (sender, mut events) = handle.into_parts();
            let _ = this.update(cx, |s, cx| {
                s.sender = Some(sender);
                s.steps[2] = Step::Done;
                s.steps[3] = Step::Running;
                cx.notify();
            });
            // 4. Resources.
            let (c4, i4) = (client.clone(), id.clone());
            let usage = tokio.spawn(async move { c4.resources(&i4).await }).await;
            let _ = this.update(cx, |s, cx| {
                if let Ok(Ok(u)) = usage {
                    s.power = u.current_state;
                    s.apply_usage(
                        u.resources.cpu_absolute,
                        u.resources.memory_bytes,
                        u.resources.disk_bytes,
                        u.resources.uptime,
                    );
                }
                s.steps[3] = Step::Done;
                s.phase = Phase::Ready;
                // Tab badges (backups 2/3, databases 1/2).
                s.load_tab(PanelTab::Backups, cx);
                s.load_tab(PanelTab::Databases, cx);
                cx.notify();
            });
            // Event pump: batches whatever arrived together into one UI update.
            while let Some(first) = events.recv().await {
                let mut batch = vec![first];
                while batch.len() < 256 {
                    match events.try_recv() {
                        Ok(ev) => batch.push(ev),
                        Err(_) => break,
                    }
                }
                let Ok(()) = this.update(cx, |s, cx| {
                    for ev in batch {
                        s.on_event(ev, cx);
                    }
                    cx.notify();
                }) else {
                    return;
                };
            }
        }));
        cx.notify();
    }

    fn connect_mock(&mut self, cx: &mut Context<Self>) {
        if self.server.is_none() {
            self.server = hub::mock::servers().into_iter().next().map(|s| s.server);
        }
        if std::env::var("HERMES_MOCK_HUB").is_ok_and(|v| v == "connecting") {
            self.steps = [Step::Done, Step::Done, Step::Running, Step::Pending];
            self.step_detail = [
                Some("painel.anacraft.com.br · 84 ms".into()),
                Some("bruno.mc".into()),
                Some("wss://br-sp-01.anacraft.com.br:8080".into()),
                None,
            ];
            self.step_started = Instant::now() - Duration::from_secs(2);
            self.power = PowerState::Unknown;
            cx.notify();
            return;
        }
        self.steps = [Step::Done; 4];
        self.phase = Phase::Ready;
        self.live = Live::Live;
        self.power = PowerState::Running;
        self.lines = hub::mock::console_lines().iter().map(|l| PanelLine::from_raw(l)).collect();
        // The command the user sent before the server echoed it.
        let at = self.lines.iter().position(|l| l.plain.starts_with("[Server]")).unwrap_or(0);
        let mut command = PanelLine::command("say Reinício às 23h para atualizar plugins");
        command.time = "22:06:02".into();
        self.lines.insert(at, command);
        for v in hub::mock::cpu_samples() {
            self.cpu.push(v);
            self.mem.push(3.0 + (v - 30.) / 200.);
            self.net.push(0.8 + (v % 7.) / 10.);
        }
        self.cpu_peak = 52.;
        self.mem_bytes = 3_328_599_654;
        self.mem_limit = 6 * 1024 * 1024 * 1024;
        self.disk_bytes = 9_019_431_321;
        self.rx_rate = 1.2 * 1024. * 1024.;
        self.tx_rate = 340. * 1024.;
        self.uptime_ms = ((3 * 60) + 12) * 60_000;
        self.uptime_at = Instant::now();
        self.ping = Some(PingInfo { players: (7, 20), version: "Paper 1.21.4".into() });
        self.load_tab(PanelTab::Backups, cx);
        self.load_tab(PanelTab::Databases, cx);
        cx.notify();
    }

    fn apply_usage(&mut self, cpu: f64, mem: u64, disk: u64, uptime: u64) {
        self.cpu.push(cpu as f32);
        self.cpu_peak = self.cpu_peak.max(cpu as f32);
        self.mem.push(mem as f32);
        self.mem_bytes = mem;
        self.disk_bytes = disk;
        self.uptime_ms = uptime;
        self.uptime_at = Instant::now();
    }

    fn on_event(&mut self, ev: ConsoleEvent, cx: &mut Context<Self>) {
        match ev {
            ConsoleEvent::Connected => {
                // The log history is sent again after each (re)connection.
                self.lines.clear();
                self.live = Live::Live;
            }
            ConsoleEvent::Output(line) | ConsoleEvent::InstallOutput(line) | ConsoleEvent::TransferLog(line) => {
                self.push_line(PanelLine::from_raw(&line));
            }
            ConsoleEvent::DaemonMessage(m) => self.push_line(PanelLine::panel(m)),
            ConsoleEvent::DaemonError(m) => {
                let mut l = PanelLine::panel(m);
                l.level = LineLevel::Error;
                self.push_line(l);
            }
            ConsoleEvent::Status(s) => {
                self.power = s;
                if s == PowerState::Offline {
                    self.uptime_ms = 0;
                }
            }
            ConsoleEvent::Stats(s) => {
                let secs = self.epoch.elapsed().as_secs_f64();
                self.rx_rate = self.rx.sample(s.network.rx_bytes, secs);
                self.tx_rate = self.tx.sample(s.network.tx_bytes, secs);
                self.net.push(((self.rx_rate + self.tx_rate) / (1024. * 1024.)) as f32);
                if s.memory_limit_bytes > 0 {
                    self.mem_limit = s.memory_limit_bytes;
                }
                self.power = s.state;
                self.apply_usage(s.cpu_absolute, s.memory_bytes, s.disk_bytes, s.uptime);
            }
            ConsoleEvent::Reconnecting { attempt, .. } => self.live = Live::Reconnecting(attempt),
            ConsoleEvent::Closed(err) => {
                self.live = Live::Closed;
                self.sender = None;
                if let Some(e) = err {
                    self.push_line(PanelLine::panel(
                        cx.global::<I18n>().message(&hermes_core::Localize::message(e.as_ref())),
                    ));
                }
            }
            ConsoleEvent::BackupCompleted { .. } => self.reload_backups(cx),
            ConsoleEvent::BackupRestoreCompleted => {
                self.push_line(PanelLine::panel(t(cx, "hub-backup-restored").to_string()))
            }
            ConsoleEvent::Deleted => self.phase = Phase::Failed(HubError::from(&PanelError::NotFound)),
            ConsoleEvent::InstallStarted
            | ConsoleEvent::InstallCompleted
            | ConsoleEvent::TransferStatus(_)
            | ConsoleEvent::TokenRefreshed => {}
        }
    }

    fn push_line(&mut self, line: PanelLine) {
        self.lines.push(line);
        if self.lines.len() > MAX_LINES {
            let extra = self.lines.len() - MAX_LINES;
            self.lines.drain(..extra);
        }
        if !self.paused {
            self.scroll.scroll_to_bottom();
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().trim_start_matches('/').to_owned();
        if text.is_empty() {
            return;
        }
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        self.history.push(&text);
        self.push_line(PanelLine::command(&text));
        if Self::mock(cx) {
            let reply = hub::mock::rcon_reply(&text);
            for l in reply.lines() {
                self.push_line(PanelLine::from_raw(&format!("[{} INFO]: {l}", super::clock_now())));
            }
            cx.notify();
            return;
        }
        let Some(sender) = self.sender.clone() else {
            self.push_line(PanelLine::panel(t(cx, "hub-console-not-live").to_string()));
            cx.notify();
            return;
        };
        let task = crate::rt::spawn(cx, async move { sender.send_command(&text).await });
        self.tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(Err(e)) = task.await {
                let msg = cx.update(|cx| cx.global::<I18n>().message(&hermes_core::Localize::message(&e)));
                let _ = this.update(cx, |s, cx| {
                    s.push_line(PanelLine::panel(msg));
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ks = &ev.keystroke;
        let plain = !(ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform || ks.modifiers.shift);
        match ks.key.as_str() {
            "up" if plain => {
                let cur = self.input.read(cx).value().to_string();
                if let Some(p) = self.history.older(&cur) {
                    self.input.update(cx, |i, cx| i.set_value(p, window, cx));
                }
                true
            }
            "down" if plain => {
                if let Some(n) = self.history.newer() {
                    self.input.update(cx, |i, cx| i.set_value(n, window, cx));
                }
                true
            }
            "tab" if plain => {
                let cur = self.input.read(cx).value().to_string();
                if let Some(c) = logic::complete(&cur, &[], 1).into_iter().next() {
                    self.input.update(cx, |i, cx| i.set_value(format!("{} ", c.line), window, cx));
                }
                true
            }
            _ => false,
        }
    }

    /// Sends a power signal through the panel API.
    pub fn power(&mut self, signal: PowerSignal, cx: &mut Context<Self>) {
        let label = match signal {
            PowerSignal::Start => "start",
            PowerSignal::Stop => "stop",
            PowerSignal::Restart => "restart",
            PowerSignal::Kill => "kill",
        };
        self.push_line(PanelLine::panel(ta(cx, "hub-power-sent", crate::args![("signal", label)]).to_string()));
        if Self::mock(cx) {
            self.power = match signal {
                PowerSignal::Start | PowerSignal::Restart => PowerState::Starting,
                PowerSignal::Stop => PowerState::Stopping,
                PowerSignal::Kill => PowerState::Offline,
            };
            cx.notify();
            return;
        }
        self.request(
            cx,
            move |c, id| async move { c.power(&id, signal).await },
            |s, r, cx| {
                if let Err(e) = r {
                    s.push_line(PanelLine::panel(super::error_text(&e, cx).to_string()));
                }
            },
        );
    }

    fn visible_lines(&self, cx: &App) -> Vec<PanelLine> {
        let q = self.log_filter.read(cx).value().to_lowercase();
        self.lines
            .iter()
            .filter(|l| self.level_filter.is_none_or(|f| l.level == f))
            .filter(|l| q.is_empty() || l.plain.to_lowercase().contains(&q))
            .cloned()
            .collect()
    }

    fn uptime_now(&self) -> u64 {
        if self.uptime_ms == 0 { 0 } else { self.uptime_ms + self.uptime_at.elapsed().as_millis() as u64 }
    }
}

/// The page entity of a server (replacing another server's page).
pub fn page(
    app: &mut HermesApp,
    conn: ConnectionId,
    server: &str,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> Entity<PanelPage> {
    let st = super::ui(app, window, cx);
    if let Some(p) = st.read(cx).panel.clone()
        && p.read(cx).conn == conn
        && p.read(cx).server_id == server
    {
        return p;
    }
    if let Some(old) = st.read(cx).panel.clone() {
        old.update(cx, |o, cx| o.close(cx));
    }
    let entity = cx.new(|cx| PanelPage::new(conn, server.to_owned(), window, cx));
    let obs = cx.observe(&entity, |_, _, cx| cx.notify());
    st.update(cx, |s, cx| {
        s.panel = Some(entity.clone());
        s.panel_subs = vec![obs];
        cx.notify();
    });
    entity.update(cx, |p, cx| p.connect(cx));
    entity
}

pub fn current(app: &HermesApp, cx: &App) -> Option<Entity<PanelPage>> {
    super::hub_ui(app, cx).and_then(|s| s.read(cx).panel.clone())
}

/// Name and players of the open server (confirmations).
pub fn server_summary(app: &HermesApp, cx: &App) -> (String, Option<(i64, i64)>) {
    let Some(p) = current(app, cx) else { return (String::new(), None) };
    let p = p.read(cx);
    let name = HubModel::existing(cx)
        .and_then(|h| p.server.as_ref().map(|s| h.read(cx).server_name(p.conn, s)))
        .unwrap_or_else(|| p.server_id.clone());
    (name, p.ping.as_ref().map(|i| i.players))
}

/// Power action (after confirmation).
pub fn power(app: &mut HermesApp, signal: PowerSignal, cx: &mut Context<HermesApp>) {
    if let Some(p) = current(app, cx) {
        p.update(cx, |p, cx| p.power(signal, cx));
    }
}

fn power_button(signal: PowerSignal, enabled: bool, cx: &mut Context<HermesApp>) -> AnyElement {
    let (id, glyph, label_id) = match signal {
        PowerSignal::Start => ("hub-power-start", IconName::Play, "hub-power-start"),
        PowerSignal::Restart => ("hub-power-restart", IconName::RotateCcw, "hub-power-restart"),
        PowerSignal::Stop => ("hub-power-stop", IconName::Square, "hub-power-stop"),
        PowerSignal::Kill => ("hub-power-kill", IconName::Zap, "hub-power-kill"),
    };
    let label = t(cx, label_id);
    if !enabled {
        return btn_disabled(id, Some(glyph), label, cx).into_any_element();
    }
    let act = move |this: &mut HermesApp, w: &mut Window, cx: &mut Context<HermesApp>| {
        let confirm = signal == PowerSignal::Kill
            || (matches!(signal, PowerSignal::Stop | PowerSignal::Restart) && super::dialog::confirm_enabled(cx));
        if confirm {
            super::dialog::ask(this, Dialog::Power(signal), w, cx);
        } else {
            power(this, signal, cx);
        }
    };
    if signal == PowerSignal::Kill {
        return super::rcon::danger_outline(id, glyph, label, cx, act);
    }
    btn(id, ButtonKind::Secondary, Some(glyph), label, cx, act).into_any_element()
}

pub fn render(
    app: &mut HermesApp,
    conn: ConnectionId,
    server: &str,
    tab: PanelTab,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let model = HubModel::get(cx);
    let Some(connection) = model.read(cx).connection(conn).cloned() else {
        return div().into_any_element();
    };
    let ConnectionTarget::Panel { url, flavor, .. } = connection.target.clone() else {
        return div().into_any_element();
    };
    let p = page(app, conn, server, window, cx);
    let (phase, power, srv, ping, uptime) = {
        let s = p.read(cx);
        (s.phase.clone(), s.power, s.server.clone(), s.ping.clone(), s.uptime_now())
    };
    let name: SharedString =
        srv.as_ref().map(|s| model.read(cx).server_name(conn, s)).unwrap_or_else(|| server.to_owned()).into();
    let ready = phase == Phase::Ready;

    // Status next to the title.
    let status: AnyElement = match &phase {
        Phase::Connecting => div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(c.warning)
            .child(super::dot(c.warning))
            .child(t(cx, "hub-connecting"))
            .into_any_element(),
        Phase::Failed(_) => div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(c.danger)
            .child(icon(IconName::CircleX, 14., c.danger))
            .child(t(cx, "hub-connection-failed"))
            .into_any_element(),
        Phase::Ready => {
            let (label, color) = super::power_label(power, cx);
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(super::dot(color))
                .child(div().text_color(color).child(label))
                .when(power == PowerState::Running && uptime > 0, |d| {
                    d.child(div().text_color(color).child(ta(
                        cx,
                        "hub-since",
                        crate::args![("time", super::uptime_label(uptime, cx).to_string())],
                    )))
                })
                .into_any_element()
        }
    };
    let address = srv.as_ref().and_then(|s| {
        s.default_allocation().map(|a| {
            format!("{}:{}", a.ip_alias.clone().filter(|x| !x.is_empty()).unwrap_or_else(|| a.ip.clone()), a.port)
        })
    });
    let mut chips = vec![meta_chip(Some(IconName::PanelsTopLeft), connection.name.clone(), c.muted, &c)];
    if let Some(v) = ping.as_ref().map(|p| p.version.clone()).filter(|v| !v.is_empty()) {
        chips.push(meta_chip(Some(IconName::Box), v, c.muted, &c));
    }
    if let Some(node) = srv.as_ref().map(|s| s.node.clone()).filter(|n| !n.is_empty()) {
        chips.push(meta_chip(Some(IconName::Server), node, c.muted, &c));
    }
    if let Some(addr) = address.clone() {
        let copy = addr.clone();
        chips.push(
            meta_chip(None, addr, c.text, &c).child(
                div()
                    .id("hub-copy-address")
                    .cursor_pointer()
                    .child(icon(IconName::Copy, 12., c.muted))
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
            ),
        );
    }
    let running = matches!(power, PowerState::Running | PowerState::Starting);
    let offline = matches!(power, PowerState::Offline);
    let panel_link = format!("{}server/{}", url, server);
    let actions = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(power_button(PowerSignal::Start, ready && offline, cx))
        .child(power_button(PowerSignal::Restart, ready && !offline, cx))
        .child(power_button(PowerSignal::Stop, ready && running, cx))
        .child(power_button(PowerSignal::Kill, ready && !offline, cx))
        .child(super::icon_btn(
            "hub-open-in-panel",
            IconName::ExternalLink,
            ta(cx, "hub-open-in-flavor", crate::args![("panel", hub::flavor_label(flavor))]),
            cx,
            move |_, _, cx| cx.open_url(&panel_link),
        ))
        .child({
            let settings =
                Route::ServerHub(HubRoute::Panel { conn, server: server.to_owned(), tab: PanelTab::Settings });
            super::icon_btn("hub-server-more", IconName::Settings, t(cx, "hub-tab-settings"), cx, move |this, _, cx| {
                this.replace_route(settings.clone(), cx)
            })
        });
    let glyph = srv.as_ref().map(|s| home_glyph(&s.name)).unwrap_or(IconName::Server);
    let header =
        super::page_header(tile(glyph, 44., c.muted, c.surface2), name, status, chips, actions.into_any_element(), &c);

    // Tab strip.
    let (backups_badge, db_badge) = {
        let s = p.read(cx);
        let limits = srv.as_ref().map(|s| s.feature_limits.clone()).unwrap_or_default();
        (
            s.data
                .backups
                .ready()
                .map(|b| format!("{}/{}", b.iter().filter(|x| x.completed_at.is_some()).count(), limits.backups)),
            s.data.databases.ready().map(|d| format!("{}/{}", d.len(), limits.databases)),
        )
    };
    let tabs =
        div().flex().flex_none().items_center().gap(px(4.)).px(px(28.)).border_b_1().border_color(c.border).children(
            PanelTab::ALL.into_iter().map(|tb| {
                let active = tb == tab;
                let badge = match tb {
                    PanelTab::Backups => backups_badge.clone(),
                    PanelTab::Databases => db_badge.clone(),
                    _ => None,
                };
                let route = Route::ServerHub(HubRoute::Panel { conn, server: server.to_owned(), tab: tb });
                activatable(
                    div()
                        .id(gpui_kit::ElementId::Name(format!("hub-tab-{tb:?}").into()))
                        .flex()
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
                        .child(icon(tb.icon(), 14., if active { c.accent } else { c.muted }))
                        .child(t(cx, tb.label_id()))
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
                                    .child(b),
                            )
                        }),
                    cx,
                    move |this, _, cx| {
                        if !super::guard_navigation(this, super::Pending::Tab(tb), cx) {
                            this.replace_route(route.clone(), cx);
                        }
                    },
                )
            }),
        );

    let body: AnyElement = match (&phase, tab) {
        (Phase::Failed(e), _) => failure(&p, e, cx),
        (Phase::Connecting, PanelTab::Console) => console_tab(&p, window, cx),
        (Phase::Connecting, _) => div()
            .flex()
            .flex_1()
            .justify_center()
            .pt(px(80.))
            .child(crate::ui::widgets::spinner(22., c.muted))
            .into_any_element(),
        (Phase::Ready, PanelTab::Console) => console_tab(&p, window, cx),
        (Phase::Ready, PanelTab::Files) => super::files::render(app, &p, window, cx),
        (Phase::Ready, other) => super::tabs::render(app, &p, other, window, cx),
    };
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(header)
        .child(tabs)
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
        .into_any_element()
}

pub fn home_glyph(name: &str) -> IconName {
    let n = name.to_lowercase();
    if n.contains("lobby") || n.contains("velocity") || n.contains("bungee") {
        IconName::Network
    } else if n.contains("criativo") || n.contains("creative") {
        IconName::Palette
    } else if n.contains("cobblemon") || n.contains("pixel") {
        IconName::Sparkles
    } else {
        IconName::TreePine
    }
}

fn level_badge(level: LineLevel, c: &crate::theme::Palette) -> (SharedString, gpui_kit::Hsla) {
    match level {
        LineLevel::Info => ("INFO".into(), c.subtle),
        LineLevel::Warn => ("WARN".into(), c.warning),
        LineLevel::Error => ("ERROR".into(), c.danger),
        LineLevel::Panel => ("PANEL".into(), c.accent),
        LineLevel::Command => ("CMD".into(), c.text),
    }
}

fn console_tab(p: &Entity<PanelPage>, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (phase, live, paused, level_filter, scroll) = {
        let s = p.read(cx);
        (s.phase.clone(), s.live.clone(), s.paused, s.level_filter, s.scroll.clone())
    };
    let ready = phase == Phase::Ready;
    let lines = p.read(cx).visible_lines(cx);
    let (warns, errors) = {
        let s = p.read(cx);
        (
            s.lines.iter().filter(|l| l.level == LineLevel::Warn).count(),
            s.lines.iter().filter(|l| l.level == LineLevel::Error).count(),
        )
    };
    let filter_input = p.read(cx).log_filter.clone();
    let level_chip = |id: &'static str,
                      level: LineLevel,
                      glyph: IconName,
                      label: String,
                      color: gpui_kit::Hsla,
                      bg: gpui_kit::Hsla,
                      cx: &mut Context<HermesApp>| {
        let active = level_filter == Some(level);
        let p = p.clone();
        activatable(
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(30.))
                .px(px(10.))
                .rounded(px(7.))
                .bg(if active { bg } else { c.surface })
                .border_1()
                .border_color(if active { color } else { c.border })
                .text_size(px(12.))
                .text_color(color)
                .cursor_pointer()
                .child(icon(glyph, 13., color))
                .child(label),
            cx,
            move |_, _, cx| {
                p.update(cx, |s, cx| {
                    s.level_filter = if s.level_filter == Some(level) { None } else { Some(level) };
                    cx.notify();
                })
            },
        )
    };
    let live_label: (SharedString, gpui_kit::Hsla) = match (&phase, &live) {
        (Phase::Connecting, _) | (_, Live::Waiting) => (t(cx, "hub-waiting-console"), c.warning),
        (_, Live::Live) => (t(cx, "hub-live-websocket"), c.success),
        (_, Live::Reconnecting(n)) => (ta(cx, "hub-reconnecting", crate::args![("attempt", *n as i64)]), c.warning),
        (_, Live::Closed) => (t(cx, "hub-console-closed"), c.muted),
    };
    let (p1, p2, p3, p4) = (p.clone(), p.clone(), p.clone(), p.clone());
    let toolbar = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div().w(px(240.)).child(
                Input::new(&filter_input).prefix(icon(IconName::Search, 15., c.muted)).suffix(keycap("Ctrl F", &c)),
            ),
        )
        .when(ready, |d| {
            d.child(level_chip(
                "hub-chip-warn",
                LineLevel::Warn,
                IconName::TriangleAlert,
                format!("WARN {warns}"),
                c.warning,
                c.warning_soft,
                cx,
            ))
            .child(level_chip(
                "hub-chip-error",
                LineLevel::Error,
                IconName::CircleX,
                format!("ERROR {errors}"),
                c.danger,
                c.danger_soft,
                cx,
            ))
        })
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(c.muted)
                .child(super::dot(live_label.1))
                .child(live_label.0),
        )
        .when(ready, |d| {
            d.child(super::icon_btn(
                "hub-log-pause",
                if paused { IconName::Play } else { IconName::Pause },
                t(cx, if paused { "hub-resume" } else { "hub-pause" }),
                cx,
                move |_, _, cx| {
                    p1.update(cx, |s, cx| {
                        s.paused = !s.paused;
                        if !s.paused {
                            s.scroll.scroll_to_bottom();
                        }
                        cx.notify();
                    })
                },
            ))
            .child(super::icon_btn("hub-log-copy", IconName::Copy, t(cx, "hub-copy-log"), cx, move |_, _, cx| {
                let text = p2
                    .read(cx)
                    .visible_lines(cx)
                    .iter()
                    .map(|l| format!("{} {}", l.time, l.plain))
                    .collect::<Vec<_>>()
                    .join("\n");
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }))
            .child(super::icon_btn("hub-log-save", IconName::Download, t(cx, "hub-save-log"), cx, move |_, _, cx| {
                save_log(&p3, cx)
            }))
            .child(super::icon_btn(
                "hub-log-clear",
                IconName::Eraser,
                t(cx, "hub-clear-log"),
                cx,
                move |_, _, cx| {
                    p4.update(cx, |s, cx| {
                        s.lines.clear();
                        cx.notify();
                    })
                },
            ))
        });

    let rows = lines.iter().enumerate().map(|(i, l)| {
        let (badge, color) = level_badge(l.level, &c);
        let error = l.level == LineLevel::Error;
        let text_color = match l.level {
            LineLevel::Warn => c.warning,
            LineLevel::Error => c.danger,
            LineLevel::Panel => c.accent,
            _ => c.text,
        };
        div()
            .id(("hub-panel-line", i))
            .flex()
            .items_start()
            .gap(px(12.))
            .px(px(10.))
            .py(px(2.))
            .rounded(px(4.))
            .when(error, |d| d.bg(c.danger_soft))
            .child(div().flex_none().w(px(58.)).whitespace_nowrap().text_color(c.subtle).child(l.time.clone()))
            .child(
                div()
                    .flex_none()
                    .w(px(44.))
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color)
                    .pt(px(2.))
                    .child(badge),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(l.level == LineLevel::Command, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .map(|d| {
                        // Daemon lines are one colour (the panel's own messages).
                        if l.level == LineLevel::Panel {
                            d.text_color(c.accent).child(l.plain.clone())
                        } else {
                            d.child(super::rcon::styled_text(&l.text, text_color, &c))
                        }
                    }),
            )
    });
    let log: AnyElement = if ready {
        div()
            .id("hub-panel-log")
            .flex()
            .flex_col()
            .p(px(8.))
            .text_size(px(12.5))
            .children(rows)
            .track_scroll(&scroll)
            .overflow_y_scroll()
            .into_any_element()
    } else {
        connecting_overlay(p, cx)
    };
    let console = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .rounded(px(12.))
        .bg(c.rail)
        .border_1()
        .border_color(c.border)
        .overflow_hidden()
        .child(log);
    let input = p.read(cx).input.clone();
    let p_key = p.clone();
    let input_row = div()
        .id("hub-panel-input")
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(42.))
        .px(px(14.))
        .rounded(px(10.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .child(div().text_color(if ready { c.accent } else { c.subtle }).font_weight(FontWeight::BOLD).child("›"))
        .child(if ready {
            div().flex_1().child(Input::new(&input).appearance(false)).into_any_element()
        } else {
            div().flex_1().text_color(c.subtle).child(t(cx, "hub-console-after-connect")).into_any_element()
        })
        .when(ready, |d| {
            d.child(keycap("↑", &c))
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-history-short")))
                .child(keycap("Tab", &c))
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-complete")))
                .child(keycap("Enter", &c))
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-send")))
        })
        .capture_key_down(cx.listener(move |_, ev: &KeyDownEvent, w, cx| {
            if p_key.update(cx, |s, cx| s.on_key(ev, w, cx)) {
                cx.stop_propagation();
            }
        }));

    div()
        .flex()
        .flex_1()
        .min_h_0()
        .gap(px(16.))
        .px(px(28.))
        .py(px(14.))
        .child(div().flex().flex_col().flex_1().min_w_0().gap(px(10.)).child(toolbar).child(console).child(input_row))
        .child(stats_column(p, cx))
        .into_any_element()
}

fn connecting_overlay(p: &Entity<PanelPage>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (steps, details, started, name) = {
        let s = p.read(cx);
        let name = s.server.as_ref().map(|x| x.name.clone()).unwrap_or_default();
        (s.steps, s.step_detail.clone(), s.step_started, name)
    };
    let labels = [
        ("hub-step-panel", None),
        ("hub-step-key", None),
        ("hub-step-console", Some("WebSocket")),
        ("hub-step-resources", None),
    ];
    let rows = labels.iter().enumerate().map(|(i, (label, prefix))| {
        let st = steps[i];
        let glyph: AnyElement = match st {
            Step::Done => icon(IconName::CircleCheck, 16., c.success).into_any_element(),
            Step::Running => crate::ui::widgets::spinner(16., c.accent),
            Step::Failed => icon(IconName::CircleX, 16., c.danger).into_any_element(),
            Step::Pending => icon(IconName::CircleDashed, 16., c.subtle).into_any_element(),
        };
        let detail: SharedString = match (&details[i], prefix, i) {
            (Some(d), Some(p), _) => format!("{p} {d}").into(),
            (Some(d), None, _) => d.clone().into(),
            (None, _, 3) => t(cx, "hub-step-resources-desc"),
            (None, Some(p), _) => (*p).into(),
            _ => SharedString::default(),
        };
        let right: SharedString = match st {
            Step::Done => "OK".into(),
            Step::Running => format!("{} s", started.elapsed().as_secs()).into(),
            _ => SharedString::default(),
        };
        div()
            .flex()
            .items_start()
            .gap(px(12.))
            .child(div().pt(px(1.)).child(glyph))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(
                        div()
                            .font_weight(if st == Step::Running { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .text_color(if st == Step::Pending { c.muted } else { c.text })
                            .child(t(cx, label)),
                    )
                    .child(div().text_size(px(11.)).text_color(c.subtle).child(detail)),
            )
            .child(div().text_size(px(11.)).text_color(if st == Step::Done { c.success } else { c.muted }).child(right))
    });
    let p_cancel = p.clone();
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(14.))
                .w(px(460.))
                .p(px(22.))
                .rounded(px(12.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border_strong)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(40.))
                                .rounded(px(20.))
                                .bg(c.surface2)
                                .child(crate::ui::widgets::spinner(20., c.accent)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(ta(
                                    cx,
                                    "hub-connecting-to",
                                    crate::args![("name", name)],
                                )))
                                .child(
                                    div().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-connecting-desc")),
                                ),
                        ),
                )
                .children(rows)
                .child(
                    div().flex().justify_end().child(
                        btn(
                            "hub-connect-cancel",
                            ButtonKind::Secondary,
                            None,
                            t(cx, "action-cancel"),
                            cx,
                            move |this, _, cx| {
                                p_cancel.update(cx, |p, cx| p.close(cx));
                                this.navigate(Route::ServerHub(HubRoute::Home), cx);
                            },
                        )
                        .child(keycap("Esc", &c)),
                    ),
                ),
        )
        .into_any_element()
}

fn stat_card(
    title: SharedString,
    glyph: IconName,
    value: SharedString,
    chart: AnyElement,
    footer: SharedString,
    cx: &App,
) -> AnyElement {
    let c = colors(cx);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(8.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(12.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(glyph, 14., c.muted))
                .child(div().flex_1().text_color(c.muted).child(title))
                .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child(value)),
        )
        .child(div().h(px(26.)).child(chart))
        .child(div().text_size(px(11.)).text_color(c.muted).child(footer))
        .into_any_element()
}

fn stats_column(p: &Entity<PanelPage>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let s = p.read(cx);
    let ready = s.phase == Phase::Ready;
    if !ready {
        let skeleton = |title: SharedString| {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(14.))
                .rounded(px(12.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border)
                .child(
                    div()
                        .flex()
                        .child(div().flex_1().text_color(c.muted).child(title))
                        .child(div().w(px(48.)).h(px(14.)).rounded(px(4.)).bg(c.surface3)),
                )
                .child(div().h(px(30.)).rounded(px(6.)).bg(c.surface2))
                .child(div().w(px(140.)).h(px(8.)).rounded(px(4.)).bg(c.surface3))
        };
        return div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(290.))
            .gap(px(10.))
            .child(skeleton(t(cx, "hub-stat-cpu")))
            .child(skeleton(t(cx, "hub-stat-memory")))
            .child(skeleton(t(cx, "hub-stat-network")))
            .child(skeleton(t(cx, "hub-stat-disk")))
            .into_any_element();
    }
    let i18n = cx.global::<I18n>();
    let srv = s.server.clone().unwrap_or_default();
    let cpu_now = s.cpu.last().unwrap_or(0.);
    let cpu_limit = srv.limits.cpu;
    let cpu_footer = if cpu_limit > 0 {
        ta(
            cx,
            "hub-stat-cpu-of",
            crate::args![
                ("limit", cpu_limit),
                ("cores", cpu_limit / 100),
                ("peak", i18n.number(f64::from(s.cpu_peak), 0))
            ],
        )
    } else {
        ta(cx, "hub-stat-cpu-peak", crate::args![("peak", i18n.number(f64::from(s.cpu_peak), 0))])
    };
    let gb = |b: f64| format!("{} GB", i18n.number(b / (1024. * 1024. * 1024.), 1));
    let mem_limit = if s.mem_limit > 0 { s.mem_limit as f64 } else { srv.limits.memory as f64 * 1024. * 1024. };
    let mem_pct =
        hub::logic::usage_fraction(s.mem_bytes as f64, mem_limit).map(|f| (f * 100.).round() as i64).unwrap_or(0);
    let mem_footer = if mem_limit > 0. {
        ta(cx, "hub-stat-of", crate::args![("limit", gb(mem_limit)), ("percent", mem_pct)])
    } else {
        t(cx, "hub-stat-unlimited")
    };
    let rate = |b: f64| {
        if b >= 1024. * 1024. {
            format!("{} MB/s", i18n.number(b / (1024. * 1024.), 1))
        } else {
            format!("{} KB/s", i18n.number(b / 1024., 0))
        }
    };
    let net_value = rate(s.rx_rate + s.tx_rate);
    let net_footer = ta(cx, "hub-stat-net", crate::args![("rx", rate(s.rx_rate)), ("tx", rate(s.tx_rate))]);
    let disk_limit = srv.limits.disk as f64 * 1024. * 1024.;
    let disk_frac = hub::logic::usage_fraction(s.disk_bytes as f64, disk_limit);
    let disk_footer = match disk_frac {
        Some(f) => {
            ta(cx, "hub-stat-disk-of", crate::args![("limit", gb(disk_limit)), ("percent", (f * 100.).round() as i64)])
        }
        None => t(cx, "hub-stat-unlimited"),
    };
    let players = s.ping.as_ref().map(|p| format!("{}/{}", p.players.0, p.players.1));
    let uptime = s.uptime_now();
    let cpu_vals: Vec<f32> = s.cpu.values().collect();
    let mem_vals: Vec<f32> = s.mem.values().collect();
    let net_vals: Vec<f32> = s.net.values().collect();
    let mem_max = if mem_limit > 0. { mem_limit as f32 } else { s.mem.max() * 1.2 };
    let cpu_max = if cpu_limit > 0 { cpu_limit as f32 } else { 100. };
    let net_max = s.net.max() * 1.3;
    let mem_series_max = if mem_vals.iter().all(|v| *v < 100.) { 6. } else { mem_max };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(290.))
        .gap(px(10.))
        .child(stat_card(
            t(cx, "hub-stat-cpu"),
            IconName::Cpu,
            format!("{} %", i18n.number(f64::from(cpu_now), 0)).into(),
            super::sparkline(cpu_vals, cpu_max / 2., c.accent),
            cpu_footer,
            cx,
        ))
        .child(stat_card(
            t(cx, "hub-stat-memory"),
            IconName::MemoryStick,
            gb(s.mem_bytes as f64).into(),
            super::sparkline(mem_vals, mem_series_max, c.accent),
            mem_footer,
            cx,
        ))
        .child(stat_card(
            t(cx, "hub-stat-network"),
            IconName::ArrowDownUp,
            net_value.into(),
            super::sparkline(net_vals, net_max, c.success),
            net_footer,
            cx,
        ))
        .child(stat_card(
            t(cx, "hub-stat-disk"),
            IconName::HardDrive,
            gb(s.disk_bytes as f64).into(),
            div()
                .pt(px(12.))
                .child(super::meter(disk_frac.unwrap_or(0.), 258., c.accent, &c).h(px(6.)))
                .into_any_element(),
            disk_footer,
            cx,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(14.))
                .rounded(px(12.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon(IconName::Timer, 14., c.muted))
                        .child(div().flex_1().text_color(c.muted).child(t(cx, "hub-stat-uptime")))
                        .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child(if uptime > 0 {
                            super::uptime_label(uptime, cx)
                        } else {
                            "—".into()
                        })),
                )
                .when_some(players, |d, pl| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(11.))
                            .text_color(c.muted)
                            .child(icon(IconName::Users, 13., c.muted))
                            .child(ta(cx, "hub-stat-players", crate::args![("players", pl)])),
                    )
                }),
        )
        .into_any_element()
}

/// "Save log": writes the visible console to a text file chosen by the user.
fn save_log(p: &Entity<PanelPage>, cx: &mut App) {
    if PanelPage::mock(cx) {
        super::toast_info(hermes_core::Message::new("toast-mock-action"), cx);
        return;
    }
    let text =
        p.read(cx).visible_lines(cx).iter().map(|l| format!("{} {}", l.time, l.plain)).collect::<Vec<_>>().join("\n");
    let name = format!("{}-console.log", p.read(cx).server_id);
    cx.spawn(async move |_| {
        if let Some(f) = rfd::AsyncFileDialog::new().set_file_name(name).save_file().await
            && let Err(e) = std::fs::write(f.path(), text)
        {
            tracing::warn!("could not save the console log: {e}");
        }
    })
    .detach();
}

fn failure(p: &Entity<PanelPage>, e: &HubError, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let conn = p.read(cx).conn;
    let auth = e.kind == hub::FailKind::Auth;
    let p_retry = p.clone();
    let tech = e.technical.clone();
    div()
        .flex()
        .flex_1()
        .justify_center()
        .pt(px(70.))
        .child(
            crate::ui::kit::card(&c)
                .w(px(600.))
                .p(px(24.))
                .gap(px(16.))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(14.))
                        .child(
                            tile(
                                if auth { IconName::KeyRound } else { IconName::Unplug },
                                44.,
                                c.danger,
                                c.danger_soft,
                            )
                            .rounded(px(22.)),
                        )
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
                                        .child(t(cx, if auth { "hub-fail-key-title" } else { "hub-fail-panel-title" })),
                                )
                                .child(div().text_color(c.muted).child(super::error_text(e, cx))),
                        ),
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
                        .child(div().font_weight(FontWeight::MEDIUM).child(t(cx, "hub-technical-details")))
                        .child(div().flex_1().truncate().text_color(c.subtle).child(tech.clone()))
                        .child(super::icon_btn(
                            "hub-panel-copy-tech",
                            IconName::Copy,
                            t(cx, "hub-copy"),
                            cx,
                            move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(tech.clone())),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(btn(
                            "hub-panel-retry",
                            ButtonKind::Primary,
                            Some(IconName::RefreshCw),
                            t(cx, "hub-retry"),
                            cx,
                            move |_, _, cx| p_retry.update(cx, |p, cx| p.connect(cx)),
                        ))
                        .child(btn(
                            "hub-panel-edit",
                            ButtonKind::Secondary,
                            Some(IconName::Pencil),
                            t(cx, if auth { "hub-update-key" } else { "hub-edit-connection" }),
                            cx,
                            move |this, w, cx| super::open_edit_dialog(this, conn, w, cx),
                        )),
                ),
        )
        .into_any_element()
}
