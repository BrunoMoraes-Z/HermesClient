//! Panel server page (frames 22, 31, 33): header with power buttons, tab strip, and the Console
//! tab (live websocket log, command input, resource sparklines from `stats` events, uptime).

use std::collections::VecDeque;
use std::future::Future;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, FollowMode, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity,
    Window, div, list, px,
};
use hermes_core::LogLevel;
use hermes_servers::log_line::{LineKind, LogLine, LogParser};
use hermes_servers::panel::{ConsoleEvent, ConsoleSender, PowerSignal, PowerState, Server, ServerId};
use hermes_servers::text::StyledText;
use hermes_servers::{ConnectionId, ConnectionTarget, PanelClient, PanelError};

use super::{Dialog, HubRoute, PanelTab, btn, btn_disabled, tile};
use crate::app::{HermesApp, Route};
use crate::i18n::{I18n, t, ta};
use crate::services::server_hub::logic::{self, CommandHistory, LineLevel, RateMeter, Series};
use crate::services::server_hub::{self as hub, HubError, HubModel, PingInfo};
use crate::theme::colors;
use crate::ui::instance_logs::{LineSelection, click_selection};
use crate::ui::kit::activatable;
use crate::ui::menu::MenuEntry;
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

/// One row of the panel console.
#[derive(Debug, Clone)]
pub struct PanelLine {
    /// Arrival order (stable across trimming; used to keep the virtual list in sync).
    seq: u64,
    /// `HH:MM:SS`: the server's own time when the line had a log prefix, else when it arrived.
    pub time: String,
    pub level: LineLevel,
    /// Continuation of the previous line (stack trace, multi-line message): drawn without its
    /// own time and badge, not counted in the WARN/ERROR chips.
    pub continuation: bool,
    pub text: StyledText,
    plain: String,
}

impl PanelLine {
    fn new(time: String, level: LineLevel, continuation: bool, text: StyledText) -> Self {
        Self { seq: 0, time, level, continuation, plain: text.plain(), text }
    }

    /// A parsed server line (prefix removed, server time and level).
    fn from_log(l: LogLine) -> Self {
        let level = match l.kind {
            LineKind::Daemon => LineLevel::Panel,
            LineKind::Echo => LineLevel::Command,
            _ => match l.level {
                LogLevel::Warn => LineLevel::Warn,
                LogLevel::Error => LineLevel::Error,
                _ => LineLevel::Info,
            },
        };
        let time = l.time.unwrap_or_else(super::clock_now);
        Self::new(time, level, l.kind == LineKind::Continuation, l.text)
    }

    /// A command sent from Hermes.
    fn command(cmd: &str) -> Self {
        Self::new(super::clock_now(), LineLevel::Command, false, StyledText::parse(cmd))
    }

    /// A message of the panel/daemon or of Hermes itself.
    fn panel(msg: String) -> Self {
        let text = StyledText::parse(&hermes_servers::text::sanitize_terminal(&msg)).trim();
        Self::new(super::clock_now(), LineLevel::Panel, false, text)
    }

    /// Plain text for the clipboard / saved logs: `time LEVEL message` (continuations as they
    /// are, commands as `time > command`).
    pub fn copy_text(&self) -> String {
        match (self.continuation, self.level) {
            (true, _) => self.plain.clone(),
            (false, LineLevel::Command) => format!("{} > {}", self.time, self.plain),
            (false, level) => format!("{} {} {}", self.time, level_label(level), self.plain),
        }
    }
}

/// Plain text of `lines[range]` (clamped), one line per row.
pub fn lines_text(lines: &[PanelLine], range: std::ops::RangeInclusive<usize>) -> String {
    let start = *range.start();
    let end = (*range.end()).min(lines.len().saturating_sub(1));
    if lines.is_empty() || start > end {
        return String::new();
    }
    lines[start..=end].iter().map(PanelLine::copy_text).collect::<Vec<_>>().join("\n")
}

fn level_label(level: LineLevel) -> &'static str {
    match level {
        LineLevel::Info => "INFO",
        LineLevel::Warn => "WARN",
        LineLevel::Error => "ERROR",
        LineLevel::Panel => "PANEL",
        LineLevel::Command => "CMD",
    }
}

/// Filter of the console view: text query (lowercase) and level chip.
type ViewKey = (String, Option<LineLevel>);

fn matches_view(line: &PanelLine, key: &ViewKey) -> bool {
    key.1.is_none_or(|f| line.level == f) && (key.0.is_empty() || line.plain.to_lowercase().contains(&key.0))
}

/// Recently sent commands whose echo (`> command`) the server's console will print.
const MAX_PENDING_ECHOES: usize = 16;

/// The selection after `gone` rows left the top of the view (`None` when it left with them).
fn shift_selection(sel: LineSelection, gone: usize) -> Option<LineSelection> {
    let range = sel.range();
    if *range.end() < gone {
        return None;
    }
    Some(LineSelection { anchor: sel.anchor.saturating_sub(gone), head: sel.head.saturating_sub(gone) })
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
    parser: LogParser,
    next_seq: u64,
    /// `lines` filtered by the view key: the rows of the virtual list.
    view: Vec<PanelLine>,
    view_key: ViewKey,
    pub list: ListState,
    focus: FocusHandle,
    selection: Option<LineSelection>,
    /// The left button went down on a row and has not been released yet.
    dragging: bool,
    /// Commands sent from Hermes whose console echo is still expected (dropped when it comes).
    echoes: VecDeque<String>,
    copied: bool,
    copied_task: Option<Task<()>>,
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
        // Every row is measured so the scrollbar thumb matches the content (rows wrap).
        let list = ListState::new(0, ListAlignment::Top, px(400.)).measure_all();
        list.set_follow_mode(FollowMode::Tail);
        // Scrolling changes whether "Jump to latest" shows.
        let weak = cx.entity().downgrade();
        list.set_scroll_handler(move |_, _, cx| {
            let _ = weak.update(cx, |_, cx| cx.notify());
        });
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
            parser: LogParser::new(),
            next_seq: 0,
            view: Vec::new(),
            view_key: ViewKey::default(),
            list,
            focus: cx.focus_handle(),
            selection: None,
            dragging: false,
            echoes: VecDeque::new(),
            copied: false,
            copied_task: None,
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
        self.clear_lines();
        for raw in hub::mock::console_lines() {
            match raw.strip_prefix(hub::mock::SENT_COMMAND) {
                // The command the user sent from Hermes before the server echoed it.
                Some(cmd) => {
                    let mut command = PanelLine::command(cmd);
                    command.time = "22:06:02".into();
                    self.push_line(command);
                    self.echoes.push_back(cmd.to_owned());
                }
                None => self.ingest(&raw),
            }
        }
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
        if let Some(ping) = hub::mock::servers().into_iter().next().and_then(|s| s.ping) {
            self.ping = Some(ping);
        }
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
                self.clear_lines();
                self.live = Live::Live;
            }
            ConsoleEvent::Output(line) | ConsoleEvent::InstallOutput(line) | ConsoleEvent::TransferLog(line) => {
                self.ingest(&line);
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

    /// One raw console line from the server: terminal noise and the log prefix are parsed away;
    /// the console's echo of a command sent from Hermes is dropped (it is already shown).
    fn ingest(&mut self, raw: &str) {
        let Some(parsed) = self.parser.push(raw) else { return };
        if parsed.kind == LineKind::Echo {
            let cmd = parsed.plain();
            let cmd = cmd.trim_start_matches('/');
            if let Some(pos) = self.echoes.iter().position(|c| c == cmd) {
                self.echoes.remove(pos);
                return;
            }
        }
        self.push_line(PanelLine::from_log(parsed));
    }

    fn push_line(&mut self, mut line: PanelLine) {
        line.seq = self.next_seq;
        self.next_seq += 1;
        if line.level == LineLevel::Panel {
            // Hermes/daemon messages interrupt a multi-line server message.
            self.parser.reset();
        }
        let shown = matches_view(&line, &self.view_key);
        self.lines.push(line.clone());
        if self.lines.len() > MAX_LINES {
            let extra = self.lines.len() - MAX_LINES;
            self.lines.drain(..extra);
            // Rows of the view that left the buffer.
            let first = self.lines.first().map_or(u64::MAX, |l| l.seq);
            let gone = self.view.iter().take_while(|l| l.seq < first).count();
            if gone > 0 {
                self.view.drain(..gone);
                self.list.splice(0..gone, 0);
                self.selection = self.selection.and_then(|s| shift_selection(s, gone));
            }
        }
        if shown {
            let at = self.view.len();
            self.view.push(line);
            self.list.splice(at..at, 1);
        }
    }

    fn clear_lines(&mut self) {
        self.lines.clear();
        self.view.clear();
        self.parser.reset();
        self.selection = None;
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
    }

    /// Rebuilds the view when the filters changed.
    fn sync_view(&mut self, cx: &App) {
        let key: ViewKey = (self.log_filter.read(cx).value().to_lowercase(), self.level_filter);
        if key == self.view_key {
            return;
        }
        self.view = self.lines.iter().filter(|l| matches_view(l, &key)).cloned().collect();
        self.view_key = key;
        self.selection = None;
        let following = self.list.is_following_tail();
        self.list.reset(self.view.len());
        if following {
            self.list.set_follow_mode(FollowMode::Tail);
        }
    }

    pub fn following(&self) -> bool {
        self.list.is_following_tail()
    }

    fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        if self.following() {
            self.list.pause_following_tail();
            cx.notify();
        } else {
            self.jump_to_latest(cx);
        }
    }

    fn selection_text(&self) -> Option<String> {
        self.selection.map(|s| lines_text(&self.view, s.range()))
    }

    fn all_text(&self) -> String {
        lines_text(&self.view, 0..=usize::MAX)
    }

    /// Writes `text` to the clipboard and shows the "Copied" feedback for a moment.
    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = true;
        self.copied_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |s, cx| {
                s.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selection_text() {
            self.copy(text, cx);
        }
    }

    fn copy_all(&mut self, cx: &mut Context<Self>) {
        let text = self.all_text();
        self.copy(text, cx);
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection = LineSelection::all(self.view.len());
        cx.notify();
    }

    /// Ctrl+A / Ctrl+C / End / Esc on the console.
    fn on_console_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        if ks.modifiers.secondary(cx) && !ks.modifiers.alt {
            match ks.key.as_str() {
                "a" => {
                    self.select_all(cx);
                    cx.stop_propagation();
                }
                "c" => {
                    self.copy_selection(cx);
                    cx.stop_propagation();
                }
                _ => {}
            }
        } else if ks.key == "end" {
            self.jump_to_latest(cx);
        } else if ks.key == "escape" && self.selection.is_some() {
            self.selection = None;
            cx.notify();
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
        self.echoes.push_back(text.clone());
        if self.echoes.len() > MAX_PENDING_ECHOES {
            self.echoes.pop_front();
        }
        if Self::mock(cx) {
            // What Wings forwards from a Paper console: the echo, then the reply lines, each
            // behind the redrawn prompt.
            self.ingest(&format!("> {text}\r"));
            let reply = hub::mock::rcon_reply(&text);
            for l in reply.lines() {
                self.ingest(&format!("> \r\u{1b}[K[{} INFO]: {l}\r", super::clock_now()));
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

/// What the server page header shows at a window width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderLayout {
    /// The node chip (the least important one) is shown.
    pub show_node: bool,
    /// Power buttons are icon-only (labels in tooltips).
    pub compact_power: bool,
}

impl HeaderLayout {
    pub fn for_width(window_width: f32) -> Self {
        Self { show_node: window_width >= 1440., compact_power: window_width < 1360. }
    }
}

/// Header chip that shrinks with an ellipsis (full text in a tooltip) instead of overflowing.
fn header_chip(
    id: &'static str,
    glyph: Option<IconName>,
    label: AnyElement,
    tip: SharedString,
    fg: gpui_kit::Hsla,
    c: &crate::theme::Palette,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(24.))
        .min_w_0()
        .max_w(px(300.))
        .px(px(8.))
        .rounded(px(6.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .text_size(px(12.))
        .text_color(fg)
        .when_some(glyph, |d, g| d.child(div().flex_none().child(icon(g, 13., fg))))
        .child(div().min_w_0().truncate().child(label))
        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
}

fn power_button(signal: PowerSignal, enabled: bool, compact: bool, cx: &mut Context<HermesApp>) -> AnyElement {
    let (id, glyph, label_id) = match signal {
        PowerSignal::Start => ("hub-power-start", IconName::Play, "hub-power-start"),
        PowerSignal::Restart => ("hub-power-restart", IconName::RotateCcw, "hub-power-restart"),
        PowerSignal::Stop => ("hub-power-stop", IconName::Square, "hub-power-stop"),
        PowerSignal::Kill => ("hub-power-kill", IconName::Zap, "hub-power-kill"),
    };
    let label = t(cx, label_id);
    if compact {
        return compact_power_button(id, glyph, label, signal, enabled, cx);
    }
    if !enabled {
        return btn_disabled(id, Some(glyph), label, cx).into_any_element();
    }
    let act = power_action(signal);
    if signal == PowerSignal::Kill {
        return super::rcon::danger_outline(id, glyph, label, cx, act);
    }
    btn(id, ButtonKind::Secondary, Some(glyph), label, cx, act).into_any_element()
}

/// Icon-only power button (narrow windows): same colours, label in the tooltip.
fn compact_power_button(
    id: &'static str,
    glyph: IconName,
    label: SharedString,
    signal: PowerSignal,
    enabled: bool,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let danger = signal == PowerSignal::Kill;
    let fg = match (enabled, danger) {
        (false, _) => c.subtle,
        (true, true) => c.danger,
        (true, false) => c.text,
    };
    let el = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(34.))
        .rounded(px(8.))
        .border_1()
        .map(|d| match (enabled, danger) {
            (false, _) => d.border_color(c.border),
            (true, true) => {
                d.bg(c.danger_soft).border_color(c.danger.opacity(0.7)).hover(move |s| s.bg(c.danger.opacity(0.2)))
            }
            (true, false) => d.bg(c.surface2).border_color(c.border).hover(move |s| s.bg(c.surface3)),
        })
        .when(enabled, |d| d.cursor_pointer())
        .child(icon(glyph, 15., fg))
        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(w, cx));
    if !enabled {
        return el.into_any_element();
    }
    activatable(el, cx, power_action(signal)).into_any_element()
}

fn power_action(signal: PowerSignal) -> impl Fn(&mut HermesApp, &mut Window, &mut Context<HermesApp>) + 'static {
    move |this: &mut HermesApp, w: &mut Window, cx: &mut Context<HermesApp>| {
        let confirm = signal == PowerSignal::Kill
            || (matches!(signal, PowerSignal::Stop | PowerSignal::Restart) && super::dialog::confirm_enabled(cx));
        if confirm {
            super::dialog::ask(this, Dialog::Power(signal), w, cx);
        } else {
            power(this, signal, cx);
        }
    }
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
    // Responsive header: below these window widths the node chip goes first, then the power
    // buttons lose their labels (tooltips keep them).
    let layout = HeaderLayout::for_width(f32::from(window.viewport_size().width));
    let plain_chip = |text: String| -> AnyElement { SharedString::from(text).into_any_element() };
    let mut chips: Vec<AnyElement> = vec![
        header_chip(
            "hub-chip-connection",
            Some(IconName::PanelsTopLeft),
            plain_chip(connection.name.clone()),
            connection.name.clone().into(),
            c.muted,
            &c,
        )
        .into_any_element(),
    ];
    if let Some(v) = ping.as_ref().map(|p| StyledText::parse(&p.version).trim()).filter(|v| !v.is_empty()) {
        // Server-provided text: `§` colours are rendered, never shown raw.
        let tip = SharedString::from(v.plain());
        let label = super::rcon::styled_runs(&v, c.muted, &c).into_any_element();
        chips.push(header_chip("hub-chip-version", Some(IconName::Box), label, tip, c.muted, &c).into_any_element());
    }
    if layout.show_node
        && let Some(node) = srv.as_ref().map(|s| s.node.clone()).filter(|n| !n.is_empty())
    {
        let tip = ta(cx, "hub-chip-node", crate::args![("node", node.clone())]);
        chips.push(
            header_chip("hub-chip-node", Some(IconName::Server), plain_chip(node), tip, c.muted, &c).into_any_element(),
        );
    }
    if let Some(addr) = address.clone() {
        let copy = addr.clone();
        let tip = ta(cx, "hub-chip-address", crate::args![("address", addr.clone())]);
        chips.push(
            header_chip("hub-chip-address", None, plain_chip(addr), tip, c.text, &c)
                .child(
                    div()
                        .id("hub-copy-address")
                        .flex_none()
                        .cursor_pointer()
                        .child(icon(IconName::Copy, 12., c.muted))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                        }),
                )
                .into_any_element(),
        );
    }
    let running = matches!(power, PowerState::Running | PowerState::Starting);
    let offline = matches!(power, PowerState::Offline);
    let panel_link = format!("{}server/{}", url, server);
    let compact = layout.compact_power;
    let actions = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .child(power_button(PowerSignal::Start, ready && offline, compact, cx))
        .child(power_button(PowerSignal::Restart, ready && !offline, compact, cx))
        .child(power_button(PowerSignal::Stop, ready && running, compact, cx))
        .child(power_button(PowerSignal::Kill, ready && !offline, compact, cx))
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
    // The strip scrolls sideways when the window is too narrow for every tab.
    let tabs = div()
        .id("hub-panel-tabs")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .px(px(28.))
        .border_b_1()
        .border_color(c.border)
        .overflow_x_scroll()
        .children(PanelTab::ALL.into_iter().map(|tb| {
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
        }));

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
    let color = match level {
        LineLevel::Info => c.subtle,
        LineLevel::Warn => c.warning,
        LineLevel::Error => c.danger,
        LineLevel::Panel => c.accent,
        LineLevel::Command => c.text,
    };
    (level_label(level).into(), color)
}

/// One console row: time, level badge and the message (wrapped, colours kept). Rows are
/// selectable like the instance Logs console (click, drag, Shift+click, right-click menu).
fn console_row(p: &Entity<PanelPage>, app: &WeakEntity<HermesApp>, i: usize, cx: &mut App) -> AnyElement {
    let c = colors(cx);
    let (line, selected) = {
        let s = p.read(cx);
        (s.view.get(i).cloned(), s.selection.is_some_and(|sel| sel.contains(i)))
    };
    let Some(l) = line else { return div().into_any_element() };
    let (badge, badge_color) = level_badge(l.level, &c);
    let error = l.level == LineLevel::Error;
    let text_color = match l.level {
        LineLevel::Warn => c.warning,
        LineLevel::Error => c.danger,
        LineLevel::Panel => c.accent,
        _ => c.text,
    };
    let (p_down, p_move, p_right) = (p.clone(), p.clone(), p.clone());
    let app = app.clone();
    div()
        .id(("hub-panel-line", i))
        .w_full()
        .flex()
        .items_start()
        .gap(px(12.))
        .px(px(10.))
        .py(px(2.))
        .rounded(px(4.))
        .cursor_text()
        .when(error, |d| d.bg(c.danger_soft))
        .when(selected, |d| d.bg(c.surface3))
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
            p_down.update(cx, |s, cx| {
                s.focus.focus(window, cx);
                s.selection = Some(click_selection(s.selection, i, ev.modifiers.shift));
                s.dragging = true;
                cx.notify();
            });
        })
        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
            p_move.update(cx, |s, cx| {
                if !s.dragging {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    s.dragging = false;
                    return;
                }
                if let Some(sel) = s.selection
                    && sel.head != i
                {
                    s.selection = Some(sel.extend_to(i));
                    cx.notify();
                }
            });
        })
        .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, window, cx| {
            let has_selection = p_right.update(cx, |s, cx| {
                s.focus.focus(window, cx);
                if !s.selection.is_some_and(|sel| sel.contains(i)) {
                    s.selection = Some(LineSelection::single(i));
                }
                cx.notify();
                s.selection.is_some()
            });
            let (p_copy, p_all, p_sel) = (p_right.clone(), p_right.clone(), p_right.clone());
            let entries = vec![
                MenuEntry::item(IconName::Copy, t(cx, "logs-menu-copy"), move |_, _, cx| {
                    p_copy.update(cx, |s, cx| s.copy_selection(cx))
                })
                .disabled(!has_selection),
                MenuEntry::item(IconName::ClipboardCopy, t(cx, "logs-menu-copy-all"), move |_, _, cx| {
                    p_all.update(cx, |s, cx| s.copy_all(cx))
                }),
                MenuEntry::Separator,
                MenuEntry::item(IconName::SquareDashedText, t(cx, "logs-menu-select-all"), move |_, _, cx| {
                    p_sel.update(cx, |s, cx| s.select_all(cx))
                }),
            ];
            let position = ev.position;
            let _ = app.update(cx, |this, cx| this.open_menu(position, entries, cx));
        })
        .child(div().flex_none().w(px(62.)).whitespace_nowrap().text_color(c.subtle).child(if l.continuation {
            SharedString::default()
        } else {
            l.time.clone().into()
        }))
        .child(
            div()
                .flex_none()
                .w(px(44.))
                .pt(px(2.))
                .text_size(px(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(badge_color)
                .child(if l.continuation { SharedString::default() } else { badge }),
        )
        .child(
            div().flex_1().min_w_0().when(l.level == LineLevel::Command, |d| d.font_weight(FontWeight::SEMIBOLD)).map(
                |d| match l.level {
                    // The panel's and Hermes' own messages are one colour.
                    LineLevel::Panel => d.text_color(c.accent).child(l.plain.clone()),
                    LineLevel::Command => d.text_color(c.text).child(format!("> {}", l.plain)),
                    _ => d.child(super::rcon::styled_runs(&l.text, text_color, &c)),
                },
            ),
        )
        .into_any_element()
}

fn console_tab(p: &Entity<PanelPage>, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let narrow = f32::from(window.viewport_size().width) < 1200.;
    p.update(cx, |s, cx| s.sync_view(cx));
    let (phase, live, level_filter, following, copied, focus, list_state, view_len, selection) = {
        let s = p.read(cx);
        (
            s.phase.clone(),
            s.live.clone(),
            s.level_filter,
            s.following(),
            s.copied,
            s.focus.clone(),
            s.list.clone(),
            s.view.len(),
            s.selection,
        )
    };
    let ready = phase == Phase::Ready;
    let at_end = list_state.is_scrolled_to_end() != Some(false);
    let show_jump = !following && view_len > 0 && !at_end;
    let (warns, errors) = {
        let s = p.read(cx);
        let count = |level| s.lines.iter().filter(|l| !l.continuation && l.level == level).count();
        (count(LineLevel::Warn), count(LineLevel::Error))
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
                .flex_none()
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
    let copy_button: AnyElement = if copied {
        div()
            .id("hub-log-copy")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(30.))
            .px(px(10.))
            .rounded(px(8.))
            .bg(c.success_soft)
            .text_color(c.success)
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .child(icon(IconName::Check, 15., c.success))
            .child(t(cx, "logs-copied"))
            .into_any_element()
    } else {
        super::icon_btn("hub-log-copy", IconName::Copy, t(cx, "hub-copy-log"), cx, move |_, _, cx| {
            p2.update(cx, |s, cx| match s.selection_text() {
                Some(text) => s.copy(text, cx),
                None => s.copy_all(cx),
            })
        })
        .into_any_element()
    };
    let toolbar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .child(
            div().w(px(240.)).flex_shrink(1.).min_w(px(140.)).child(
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
        .child({
            // Narrow windows keep only the dot (the label moves to a tooltip).
            let tip = live_label.0.clone();
            div()
                .id("hub-live-state")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(c.muted)
                .child(super::dot(live_label.1))
                .when(!narrow, |d| d.child(live_label.0))
                .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
        })
        .when(ready, |d| {
            d.child(
                super::icon_btn(
                    "hub-log-pause",
                    if following { IconName::Pause } else { IconName::Play },
                    t(cx, if following { "hub-pause" } else { "hub-resume" }),
                    cx,
                    move |_, _, cx| p1.update(cx, |s, cx| s.toggle_follow(cx)),
                )
                .when(!following, |d| d.bg(c.surface3)),
            )
            .child(copy_button)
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
                        s.clear_lines();
                        cx.notify();
                    })
                },
            ))
        });

    let log: AnyElement = if ready {
        let mono = cx.global::<crate::theme::ActiveTheme>().fonts.mono.clone();
        let p_rows = p.clone();
        let app: WeakEntity<HermesApp> = cx.entity().downgrade();
        let rows = list(list_state.clone(), move |i, _, cx| console_row(&p_rows, &app, i, cx)).size_full();
        let (p_key, p_up, p_jump) = (p.clone(), p.clone(), p.clone());
        div()
            .id("hub-panel-log")
            .relative()
            .size_full()
            .p(px(8.))
            .font_family(mono)
            .text_size(px(12.))
            .track_focus(&focus)
            .on_key_down(move |ev: &KeyDownEvent, _, cx| p_key.update(cx, |s, cx| s.on_console_key(ev, cx)))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| p_up.update(cx, |s, _| s.dragging = false))
            .child(rows)
            .child(
                div()
                    .id("hub-panel-scrollbar")
                    .absolute()
                    .top(px(4.))
                    .right(px(2.))
                    .bottom(px(4.))
                    .w(Scrollbar::width())
                    .child(Scrollbar::vertical(&list_state).id("hub-panel-scrollbar-v").mode(ScrollbarMode::Always)),
            )
            .when(show_jump, |d| {
                d.child(
                    div()
                        .id("hub-log-jump")
                        .absolute()
                        .bottom(px(14.))
                        .right(px(24.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(30.))
                        .px(px(12.))
                        .rounded(px(15.))
                        .bg(c.accent)
                        .text_color(c.accent_fg)
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .shadow_lg()
                        .hover(move |s| s.bg(c.accent_hover))
                        .child(icon(IconName::ArrowDown, 14., c.accent_fg))
                        .child(t(cx, "logs-jump-latest"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| p_jump.update(cx, |s, cx| s.jump_to_latest(cx))),
                )
            })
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
        .flex_none()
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
            div().flex_1().min_w_0().child(Input::new(&input).appearance(false)).into_any_element()
        } else {
            div().flex_1().text_color(c.subtle).child(t(cx, "hub-console-after-connect")).into_any_element()
        })
        .when(ready, |d| {
            d.child(keycap("↑", &c))
                .child(div().flex_none().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-history-short")))
                .child(keycap("Tab", &c))
                .child(div().flex_none().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-complete")))
                .child(keycap("Enter", &c))
                .child(div().flex_none().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-send")))
        })
        .capture_key_down(cx.listener(move |_, ev: &KeyDownEvent, w, cx| {
            if p_key.update(cx, |s, cx| s.on_key(ev, w, cx)) {
                cx.stop_propagation();
            }
        }));
    let footer = selection.filter(|s| s.range().count() > 1).map(|sel| {
        div().flex_none().text_size(px(12.)).text_color(c.subtle).child(ta(
            cx,
            "logs-selected-count",
            crate::args![("count", sel.range().count() as i64)],
        ))
    });

    div()
        .flex()
        .flex_1()
        .min_h_0()
        .gap(px(16.))
        .px(px(28.))
        .py(px(14.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(10.))
                .child(toolbar)
                .child(console)
                .children(footer)
                .child(input_row),
        )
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
    let text = p.read(cx).all_text();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(raws: &[&str]) -> Vec<PanelLine> {
        let mut p = LogParser::new();
        raws.iter().filter_map(|r| p.push(r)).map(PanelLine::from_log).collect()
    }

    #[test]
    fn wings_lines_become_clean_rows() {
        let rows = parsed(&[
            ">....>....[15:39:02 INFO]: [Essentials] CONSOLE issued server command: /list",
            "> \r\u{1b}[K[15:39:03 ERROR]: Could not pass event",
            "\tat a.B.c(B.java:1)",
            "\u{1b}[33m\u{1b}[1m[Pterodactyl Daemon]:\u{1b}[39m Server marked as running...",
            "> list\r",
            "> ",
        ]);
        assert_eq!(rows.len(), 5, "the bare prompt is dropped");
        assert_eq!((rows[0].time.as_str(), rows[0].level), ("15:39:02", LineLevel::Info));
        assert_eq!(rows[0].plain, "[Essentials] CONSOLE issued server command: /list");
        assert_eq!((rows[1].level, rows[1].continuation), (LineLevel::Error, false));
        assert_eq!((rows[2].level, rows[2].continuation, rows[2].time.as_str()), (LineLevel::Error, true, "15:39:03"));
        assert_eq!((rows[3].level, rows[3].plain.as_str()), (LineLevel::Panel, "Server marked as running..."));
        assert_eq!((rows[4].level, rows[4].plain.as_str()), (LineLevel::Command, "list"));
    }

    #[test]
    fn copy_text_formats_rows() {
        let rows = parsed(&["[10:00:00 WARN]: careful", "\tat x.Y.z(Y.java:2)"]);
        let mut cmd = PanelLine::command("say hi");
        cmd.time = "10:00:01".into();
        let all = [rows, vec![cmd]].concat();
        assert_eq!(lines_text(&all, 0..=usize::MAX), "10:00:00 WARN careful\n\tat x.Y.z(Y.java:2)\n10:00:01 > say hi");
        assert_eq!(lines_text(&all, 2..=2), "10:00:01 > say hi");
        assert_eq!(lines_text(&all, 5..=9), "");
        assert_eq!(lines_text(&[], 0..=0), "");
    }

    #[test]
    fn view_filter_and_selection_shift() {
        let rows = parsed(&["[10:00:00 INFO]: Hello World", "[10:00:01 ERROR]: Boom"]);
        assert!(matches_view(&rows[0], &(String::new(), None)));
        assert!(matches_view(&rows[0], &("world".into(), None)));
        assert!(!matches_view(&rows[0], &(String::new(), Some(LineLevel::Error))));
        assert!(matches_view(&rows[1], &("boom".into(), Some(LineLevel::Error))));

        let sel = LineSelection { anchor: 5, head: 2 };
        assert_eq!(shift_selection(sel, 2).map(|s| s.range()), Some(0..=3));
        assert_eq!(shift_selection(sel, 4).map(|s| s.range()), Some(0..=1));
        assert_eq!(shift_selection(sel, 6), None, "the whole selection left the buffer");
    }

    #[test]
    fn header_collapses_node_then_labels() {
        assert_eq!(HeaderLayout::for_width(1570.), HeaderLayout { show_node: true, compact_power: false });
        assert_eq!(HeaderLayout::for_width(1400.), HeaderLayout { show_node: false, compact_power: false });
        assert_eq!(HeaderLayout::for_width(1280.), HeaderLayout { show_node: false, compact_power: true });
        assert_eq!(HeaderLayout::for_width(1024.), HeaderLayout { show_node: false, compact_power: true });
    }
}
