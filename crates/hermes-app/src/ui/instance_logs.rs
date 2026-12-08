//! Instance → Logs tab (prototype frame 07): virtualized console fed by the running session's log
//! stream, level filters, text filter, sandbox events highlighted, and past sessions from
//! `.minecraft/logs/`.
//!
//! The console fills the rest of the page and owns its scroll: it follows the tail while the view
//! is at the bottom, stops following as soon as the user scrolls up ("Jump to latest" brings it
//! back), and supports line selection (click, drag, Shift+click, Ctrl+A), Ctrl+C and a context menu.

use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, ScrollEvent, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, WeakEntity, Window,
    div, point, px, uniform_list,
};

use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::model::InstanceVm;
use crate::services::AppModels;
use crate::services::logs::{self as svc, LogFile, LogKind, LogLine};
use crate::theme::colors;
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::{icon, icon_button};

const LINE_HEIGHT: f32 = 21.;
/// How long the "Copied" feedback stays visible.
const COPIED_FEEDBACK: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, PartialEq)]
pub enum LogSource {
    /// The running (or last finished) session of this launcher run.
    Live,
    /// A file from `.minecraft/logs/`.
    File(LogFile),
}

/// Line-granular selection in the (filtered) console: `anchor` is where the selection started,
/// `head` where it currently ends (either order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineSelection {
    pub anchor: usize,
    pub head: usize,
}

impl LineSelection {
    pub fn single(line: usize) -> Self {
        Self { anchor: line, head: line }
    }

    /// Every line of a console with `len` lines (`None` when empty).
    pub fn all(len: usize) -> Option<Self> {
        (len > 0).then(|| Self { anchor: 0, head: len - 1 })
    }

    pub fn range(&self) -> RangeInclusive<usize> {
        self.anchor.min(self.head)..=self.anchor.max(self.head)
    }

    pub fn contains(&self, line: usize) -> bool {
        self.range().contains(&line)
    }

    /// Moves the free end to `line` (drag, Shift+click), keeping the anchor.
    pub fn extend_to(self, line: usize) -> Self {
        Self { anchor: self.anchor, head: line }
    }

    /// Keeps the selection inside a console of `len` lines.
    pub fn clamp(self, len: usize) -> Option<Self> {
        if len == 0 || self.anchor.min(self.head) >= len {
            return None;
        }
        Some(Self { anchor: self.anchor.min(len - 1), head: self.head.min(len - 1) })
    }
}

/// Click on a line: Shift extends the current selection, otherwise the line alone is selected.
pub fn click_selection(current: Option<LineSelection>, line: usize, shift: bool) -> LineSelection {
    match current {
        Some(sel) if shift => sel.extend_to(line),
        _ => LineSelection::single(line),
    }
}

/// One console line as plain text, in the game's log format (`[time] [thread/LEVEL]: text`).
/// Continuation lines (stack traces) have no time/thread and are copied as they are.
pub fn format_line(line: &LogLine, text: &str) -> String {
    if line.time.is_empty() && line.thread.is_empty() {
        text.to_owned()
    } else {
        format!("[{}] [{}/{}]: {}", line.time, line.thread, line.kind.label(), text)
    }
}

/// Plain text of `lines[range]` (clamped), one line per row. `text` resolves a line's message
/// (launcher lines are localized).
pub fn lines_text(lines: &[LogLine], range: RangeInclusive<usize>, text: impl Fn(&LogLine) -> String) -> String {
    let start = *range.start();
    let end = (*range.end()).min(lines.len().saturating_sub(1));
    if lines.is_empty() || start > end {
        return String::new();
    }
    lines[start..=end].iter().map(|l| format_line(l, &text(l))).collect::<Vec<_>>().join("\n")
}

fn display_text(line: &LogLine, cx: &App) -> String {
    match &line.message {
        Some(m) => cx.global::<I18n>().message(m),
        None => line.text.clone(),
    }
}

pub struct LogsState {
    pub instance_id: String,
    pub source: LogSource,
    pub files: Vec<LogFile>,
    pub file_lines: Option<Arc<Vec<LogLine>>>,
    /// The selected file could not be shown (compressed).
    pub file_unsupported: bool,
    /// The newest log file was opened automatically (no session in this launcher run).
    auto_opened: bool,
    pub levels: HashSet<LogKind>,
    /// Keep the view on the last line (on while the view is at the bottom).
    pub follow: bool,
    pub query: Entity<InputState>,
    pub scroll: UniformListScrollHandle,
    focus: FocusHandle,
    selection: Option<LineSelection>,
    /// The left button went down on a line and has not been released yet.
    dragging: bool,
    /// "Copied" feedback on the copy button.
    copied: bool,
    copied_task: Option<Task<()>>,
    filtered: Arc<Vec<LogLine>>,
    cache_key: Option<(u64, usize, String, Vec<LogKind>)>,
    /// Source/filters of the selection (it is cleared when they change).
    selection_key: Option<(String, Vec<LogKind>)>,
    task: Option<Task<()>>,
    _sub: Subscription,
}

impl LogsState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe(&query, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            instance_id: String::new(),
            source: LogSource::Live,
            files: Vec::new(),
            file_lines: None,
            file_unsupported: false,
            auto_opened: false,
            levels: [LogKind::Info, LogKind::Warn, LogKind::Error, LogKind::Sandbox].into_iter().collect(),
            follow: true,
            query,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            selection: None,
            dragging: false,
            copied: false,
            copied_task: None,
            filtered: Arc::new(Vec::new()),
            cache_key: None,
            selection_key: None,
            task: None,
            _sub: sub,
        }
    }

    fn ensure(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        if self.instance_id == inst.id {
            return;
        }
        self.instance_id = inst.id.clone();
        self.source = LogSource::Live;
        self.file_lines = None;
        self.cache_key = None;
        self.selection = None;
        self.follow = true;
        self.auto_opened = false;
        self.refresh_files(inst, cx);
    }

    fn refresh_files(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        let Some(game) = inst.game_dir() else { return };
        let task = crate::rt::spawn_blocking(cx, move || svc::list_log_files(&game));
        self.task = Some(cx.spawn(async move |this, cx| {
            if let Ok(files) = task.await {
                let _ = this.update(cx, |s, cx| {
                    s.files = files;
                    cx.notify();
                });
            }
        }));
    }

    fn show_live(&mut self, cx: &mut Context<Self>) {
        self.source = LogSource::Live;
        self.follow = true;
        self.cache_key = None;
        self.selection = None;
        cx.notify();
    }

    fn open_file(&mut self, file: LogFile, cx: &mut Context<Self>) {
        self.source = LogSource::File(file.clone());
        self.file_lines = None;
        self.file_unsupported = false;
        self.cache_key = None;
        self.selection = None;
        let task = crate::rt::spawn_blocking(cx, move || svc::read_log_file(&file));
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(Some(lines))) => s.file_lines = Some(Arc::new(lines)),
                    Ok(Ok(None)) => {
                        s.file_unsupported = true;
                        s.file_lines = Some(Arc::new(Vec::new()));
                    }
                    Ok(Err(e)) => {
                        tracing::warn!("could not read the log: {e}");
                        s.file_lines = Some(Arc::new(Vec::new()));
                    }
                    Err(e) => tracing::warn!("log task failed: {e}"),
                }
                // A finished file opens at its end, like a live session.
                s.follow = true;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Filters `lines` (cached by revision/filters).
    fn filtered(&mut self, revision: u64, lines: &[LogLine], query: String) -> Arc<Vec<LogLine>> {
        let mut levels: Vec<LogKind> = self.levels.iter().copied().collect();
        levels.sort_by_key(|l| *l as u8);
        let source = match &self.source {
            LogSource::Live => String::new(),
            LogSource::File(f) => f.name.clone(),
        };
        let sel_key = (format!("{source}\u{0}{query}"), levels.clone());
        if self.selection_key.as_ref() != Some(&sel_key) {
            self.selection = None;
            self.selection_key = Some(sel_key);
        }
        let key = (revision, lines.len(), query.clone(), levels);
        if self.cache_key.as_ref() == Some(&key) {
            return self.filtered.clone();
        }
        let q = query.to_lowercase();
        let out: Vec<LogLine> = lines
            .iter()
            .filter(|l| self.levels.contains(&l.kind))
            .filter(|l| q.is_empty() || l.text.to_lowercase().contains(&q) || l.thread.to_lowercase().contains(&q))
            .cloned()
            .collect();
        self.selection = self.selection.and_then(|s| s.clamp(out.len()));
        self.filtered = Arc::new(out);
        self.cache_key = Some(key);
        self.filtered.clone()
    }

    fn selection_text(&self, cx: &App) -> Option<String> {
        let sel = self.selection?;
        Some(lines_text(&self.filtered, sel.range(), |l| display_text(l, cx)))
    }

    fn all_text(&self, cx: &App) -> String {
        lines_text(&self.filtered, 0..=usize::MAX, |l| display_text(l, cx))
    }

    /// Writes `text` to the clipboard and shows the "Copied" feedback for a moment.
    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = true;
        self.copied_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FEEDBACK).await;
            let _ = this.update(cx, |s, cx| {
                s.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selection_text(cx) {
            self.copy(text, cx);
        }
    }

    fn copy_all(&mut self, cx: &mut Context<Self>) {
        let text = self.all_text(cx);
        self.copy(text, cx);
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection = LineSelection::all(self.filtered.len());
        cx.notify();
    }

    fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.follow = true;
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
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

    /// Wheel over the console: scrolling up stops following the tail; reaching the bottom resumes.
    fn on_wheel(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        let dy = ev.delta.pixel_delta(px(LINE_HEIGHT)).y;
        if dy > px(0.) {
            if self.follow {
                self.follow = false;
                cx.notify();
            }
        } else if !self.follow && self.scroll.is_scrolled_to_end() != Some(false) {
            self.follow = true;
            cx.notify();
        }
    }
}

impl HermesApp {
    pub fn render_logs_tab(&mut self, inst: &InstanceVm, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let st = self.screen::<LogsState>(cx, |cx| cx.new(|cx| LogsState::new(window, cx)));
        st.update(cx, |s, cx| s.ensure(inst, cx));
        let placeholder = t(cx, "logs-filter-placeholder");
        st.update(cx, |s, cx| s.query.update(cx, |i, cx| i.set_placeholder(placeholder, window, cx)));

        // Current lines.
        let sessions = AppModels::get(cx).sessions;
        let (live_lines, revision, running, pid, started, sandbox_events, has_live) = {
            let s = sessions.read(cx);
            match s.for_logs(&inst.id) {
                Some(g) => (
                    Some(g.logs.clone()),
                    g.revision,
                    g.is_running(),
                    g.pid,
                    g.started_label.clone(),
                    g.sandbox_events,
                    true,
                ),
                None => (None, 0, false, None, String::new(), 0, false),
            }
        };
        // Without a session in this run, show the newest log file (usually latest.log).
        st.update(cx, |s, cx| {
            if !has_live
                && !s.auto_opened
                && s.source == LogSource::Live
                && let Some(f) = s.files.first().cloned()
            {
                s.auto_opened = true;
                s.open_file(f, cx);
            }
        });
        let source = st.read(cx).source.clone();
        let query = st.read(cx).query.read(cx).value().to_string();
        let (lines, rev): (Vec<LogLine>, u64) = match &source {
            LogSource::Live => (live_lines.unwrap_or_default(), revision),
            LogSource::File(_) => (st.read(cx).file_lines.as_deref().cloned().unwrap_or_default(), u64::MAX),
        };
        let filtered = st.update(cx, |s, _| s.filtered(rev, &lines, query));
        let (follow, levels, file_unsupported, selection, copied, focus) = {
            let s = st.read(cx);
            (s.follow, s.levels.clone(), s.file_unsupported, s.selection, s.copied, s.focus.clone())
        };
        let scroll = st.read(cx).scroll.clone();
        if follow && !filtered.is_empty() {
            scroll.scroll_to_item(filtered.len() - 1, ScrollStrategy::Bottom);
        }
        let at_end = scroll.is_scrolled_to_end() != Some(false);

        // Session selector.
        let source_label: SharedString = match &source {
            LogSource::Live if running => ta(cx, "logs-current-session", crate::args![("time", started.clone())]),
            LogSource::Live if has_live => ta(cx, "logs-last-session", crate::args![("time", started.clone())]),
            LogSource::Live => t(cx, "logs-no-session"),
            LogSource::File(f) => f.name.clone().into(),
        };
        let st_menu = st.clone();
        let inst_menu = inst.clone();
        let selector = div()
            .id("logs-source")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(34.))
            .px(px(12.))
            .rounded(px(8.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .cursor_pointer()
            .child(icon(IconName::ClockArrowUp, 15., c.muted))
            .child(div().max_w(px(220.)).truncate().font_weight(FontWeight::MEDIUM).child(source_label))
            .child(icon(IconName::ChevronDown, 14., c.muted))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    let files = st_menu.read(cx).files.clone();
                    let mut entries = Vec::new();
                    let st_live = st_menu.clone();
                    entries.push(MenuEntry::item(IconName::Activity, t(cx, "logs-live"), move |_, _, cx| {
                        st_live.update(cx, |s, cx| s.show_live(cx))
                    }));
                    if !files.is_empty() {
                        entries.push(MenuEntry::Header(t(cx, "logs-history")));
                    }
                    for f in files.into_iter().take(20) {
                        let st_f = st_menu.clone();
                        let label: SharedString = f.name.clone().into();
                        entries.push(MenuEntry::item(IconName::FileText, label, move |_, _, cx| {
                            let f = f.clone();
                            st_f.update(cx, |s, cx| s.open_file(f, cx))
                        }));
                    }
                    let st_r = st_menu.clone();
                    let inst_r = inst_menu.clone();
                    entries.push(MenuEntry::Separator);
                    entries.push(MenuEntry::item(
                        IconName::RefreshCw,
                        t(cx, "logs-refresh-history"),
                        move |_, _, cx| st_r.update(cx, |s, cx| s.refresh_files(&inst_r, cx)),
                    ));
                    this.open_menu(point(ev.position.x, ev.position.y + px(16.)), entries, cx);
                }),
            );

        let level_chip = |kind: LogKind, active: bool| {
            let dot = match kind {
                LogKind::Info => c.muted,
                LogKind::Warn => c.warning,
                LogKind::Error => c.danger,
                LogKind::Sandbox => c.accent,
                LogKind::Debug => c.subtle,
            };
            let st_l = st.clone();
            div()
                .id(SharedString::from(format!("log-level-{}", kind.label())))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .border_1()
                .map(|d| {
                    if active {
                        d.bg(c.surface2).border_color(c.border_strong).text_color(c.text)
                    } else {
                        d.border_color(c.border).text_color(c.subtle)
                    }
                })
                .child(div().size(px(6.)).rounded(px(3.)).bg(dot))
                .child(kind.label())
                .on_click(move |_, _, cx| {
                    st_l.update(cx, |s, cx| {
                        if !s.levels.remove(&kind) {
                            s.levels.insert(kind);
                        }
                        cx.notify();
                    })
                })
                .into_any_element()
        };
        let chips: Vec<AnyElement> = LogKind::ALL.into_iter().map(|k| level_chip(k, levels.contains(&k))).collect();

        let mono = cx.global::<crate::theme::ActiveTheme>().fonts.mono.clone();
        let list_lines = filtered.clone();
        let st_list = st.clone();
        let app: WeakEntity<HermesApp> = cx.entity().downgrade();
        let console = uniform_list("log-lines", filtered.len(), move |range, _, cx| {
            let i18n = cx.global::<I18n>();
            range
                .filter_map(|i| list_lines.get(i).map(|l| (i, l)))
                .map(|(i, l)| {
                    let (level_fg, row_bg, text_fg) = match l.kind {
                        LogKind::Warn => (c.warning, None, c.text),
                        LogKind::Error => (c.danger, Some(c.danger_soft), c.danger),
                        LogKind::Sandbox => (c.accent, Some(c.accent_soft), c.text),
                        LogKind::Debug => (c.subtle, None, c.muted),
                        LogKind::Info => (c.subtle, None, c.text),
                    };
                    let selected = selection.is_some_and(|s| s.contains(i));
                    let st_down = st_list.clone();
                    let st_move = st_list.clone();
                    let st_right = st_list.clone();
                    let app = app.clone();
                    div()
                        .id(("log-line", i))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .h(px(LINE_HEIGHT))
                        .px(px(10.))
                        .rounded(px(4.))
                        .cursor_text()
                        .when_some(row_bg, |d, bg| d.bg(bg))
                        .when(selected, |d| d.bg(c.surface3))
                        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                            st_down.update(cx, |s, cx| {
                                s.focus.focus(window, cx);
                                s.selection = Some(click_selection(s.selection, i, ev.modifiers.shift));
                                s.dragging = true;
                                cx.notify();
                            });
                        })
                        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
                            st_move.update(cx, |s, cx| {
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
                            let has_selection = st_right.update(cx, |s, cx| {
                                s.focus.focus(window, cx);
                                if !s.selection.is_some_and(|sel| sel.contains(i)) {
                                    s.selection = Some(LineSelection::single(i));
                                }
                                cx.notify();
                                s.selection.is_some()
                            });
                            let st_copy = st_right.clone();
                            let st_all = st_right.clone();
                            let st_sel = st_right.clone();
                            let entries = vec![
                                MenuEntry::item(IconName::Copy, t(cx, "logs-menu-copy"), move |_, _, cx| {
                                    st_copy.update(cx, |s, cx| s.copy_selection(cx))
                                })
                                .disabled(!has_selection),
                                MenuEntry::item(
                                    IconName::ClipboardCopy,
                                    t(cx, "logs-menu-copy-all"),
                                    move |_, _, cx| st_all.update(cx, |s, cx| s.copy_all(cx)),
                                ),
                                MenuEntry::Separator,
                                MenuEntry::item(
                                    IconName::SquareDashedText,
                                    t(cx, "logs-menu-select-all"),
                                    move |_, _, cx| st_sel.update(cx, |s, cx| s.select_all(cx)),
                                ),
                            ];
                            let position = ev.position;
                            let _ = app.update(cx, |this, cx| this.open_menu(position, entries, cx));
                        })
                        .child(div().w(px(64.)).flex_none().text_color(c.subtle).child(l.time.clone()))
                        .child(
                            div()
                                .w(px(64.))
                                .flex_none()
                                .text_size(px(10.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(level_fg)
                                .child(if l.time.is_empty() { "" } else { l.kind.label() }),
                        )
                        .child(div().w(px(110.)).flex_none().truncate().text_color(c.subtle).child(l.thread.clone()))
                        .child(div().flex_1().min_w_0().truncate().text_color(text_fg).child(match &l.message {
                            Some(m) => i18n.message(m),
                            None => l.text.clone(),
                        }))
                })
                .collect()
        })
        .track_scroll(&scroll)
        .size_full()
        .font_family(mono)
        .text_size(px(12.));

        let st_follow = st.clone();
        let st_copy = st.clone();
        let logs_dir = inst.game_dir().map(|g| g.join("logs"));
        let iid = inst.id.clone();
        let empty_text = if file_unsupported {
            Some(t(cx, "logs-compressed"))
        } else if filtered.is_empty() && !has_live && matches!(source, LogSource::Live) {
            Some(t(cx, "logs-empty"))
        } else {
            None
        };
        let simulated =
            crate::services::launch::SIMULATED && has_live && matches!(source, LogSource::Live) && inst.dir.is_some();
        let show_jump = !follow && !filtered.is_empty() && !at_end;

        let copy_button = if copied {
            div()
                .id("logs-copy")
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
                .tooltip({
                    let tip = t(cx, "logs-copied");
                    move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                })
        } else {
            icon_button("logs-copy", IconName::Copy, 30., false, cx).tooltip({
                let tip = t(cx, "logs-copy");
                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
            })
        }
        .on_click(move |_, _, cx| st_copy.update(cx, |s, cx| s.copy_all(cx)));

        let st_key = st.clone();
        let st_wheel = st.clone();
        let st_up = st.clone();
        let st_bar = st.clone();
        let st_jump = st.clone();
        let console_panel = div()
            .id("logs-console")
            .relative()
            .flex_1()
            .min_h_0()
            .p(px(10.))
            .rounded(px(12.))
            .bg(c.rail)
            .border_1()
            .border_color(c.border)
            .overflow_hidden()
            .track_focus(&focus)
            .on_key_down(move |ev: &KeyDownEvent, _, cx| st_key.update(cx, |s, cx| s.on_key(ev, cx)))
            .on_scroll(move |ev: &ScrollEvent, _, cx| st_wheel.update(cx, |s, cx| s.on_wheel(ev, cx)))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| st_up.update(cx, |s, _| s.dragging = false))
            .map(|d| match empty_text {
                Some(text) => d.child(div().p(px(10.)).text_color(c.muted).child(text)),
                None => d
                    .child(console)
                    .child(
                        // Dragging the scrollbar is a manual scroll too: stop following.
                        div()
                            .id("logs-scrollbar")
                            .absolute()
                            .top(px(4.))
                            .right(px(2.))
                            .bottom(px(4.))
                            .w(Scrollbar::width())
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                st_bar.update(cx, |s, cx| {
                                    s.follow = false;
                                    cx.notify();
                                })
                            })
                            .child(Scrollbar::vertical(&scroll).id("logs-scrollbar-v")),
                    )
                    .when(show_jump, |d| {
                        d.child(
                            div()
                                .id("logs-jump")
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
                                .on_click(move |_, _, cx| st_jump.update(cx, |s, cx| s.jump_to_latest(cx))),
                        )
                    }),
            });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .gap(px(12.))
            .px(px(28.))
            .py(px(18.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .child(selector)
                    .child(div().w(px(6.)))
                    .children(chips)
                    .child(div().w(px(220.)).ml(px(6.)).child(Input::new(&st.read(cx).query.clone()).prefix(icon(
                        IconName::Search,
                        14.,
                        c.muted,
                    ))))
                    .child(div().flex_1())
                    .child(
                        icon_button("logs-follow", IconName::ArrowDownToLine, 30., false, cx)
                            .when(follow, |d| d.bg(c.surface3))
                            .tooltip({
                                let tip = t(cx, "logs-follow");
                                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                            })
                            .on_click(move |_, _, cx| {
                                st_follow.update(cx, |s, cx| {
                                    if s.follow {
                                        s.follow = false;
                                        cx.notify();
                                    } else {
                                        s.jump_to_latest(cx);
                                    }
                                })
                            }),
                    )
                    .child(copy_button)
                    .child(
                        icon_button("logs-folder", IconName::FolderOpen, 30., false, cx)
                            .tooltip({
                                let tip = t(cx, "logs-open-folder");
                                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                            })
                            .on_click(move |_, _, cx| {
                                if let Some(d) = &logs_dir {
                                    let _ = std::fs::create_dir_all(d);
                                    cx.open_with_system(d);
                                }
                            }),
                    ),
            )
            .when(simulated, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(c.warning_soft)
                        .text_size(px(12.))
                        .child(icon(IconName::Construction, 14., c.warning))
                        .child(t(cx, "logs-simulated")),
                )
            })
            .child(console_panel)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(div().size(px(7.)).rounded(px(4.)).bg(if running { c.success } else { c.subtle }))
                    .child(if running {
                        match pid {
                            Some(p) => ta(cx, "logs-running-pid", crate::args![("pid", i64::from(p))]),
                            None => t(cx, "status-running"),
                        }
                    } else {
                        t(cx, "logs-not-running")
                    })
                    .child(div().text_color(c.subtle).child(ta(
                        cx,
                        "logs-line-count",
                        crate::args![("count", filtered.len() as i64)],
                    )))
                    .when_some(selection.filter(|s| s.range().count() > 1), |d, sel| {
                        d.child(div().text_color(c.subtle).child(ta(
                            cx,
                            "logs-selected-count",
                            crate::args![("count", sel.range().count() as i64)],
                        )))
                    })
                    .child(div().flex_1())
                    .when(sandbox_events > 0, |d| {
                        d.child(div().text_color(c.accent).child(ta(
                            cx,
                            "logs-sandbox-events",
                            crate::args![("count", i64::from(sandbox_events))],
                        )))
                    })
                    .when(running, |d| {
                        d.child(
                            div()
                                .id("logs-stop")
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .text_color(c.text)
                                .hover(move |s| s.bg(c.surface2))
                                .child(div().size(px(10.)).rounded(px(2.)).border_1().border_color(c.danger))
                                .child(t(cx, "action-stop"))
                                .on_click(move |_, _, cx| {
                                    AppModels::get(cx).sessions.update(cx, |s, cx| s.stop(&iid, cx))
                                }),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// Number formatting helper for the footer (kept here for the log counters).
pub fn format_count(n: usize, cx: &gpui_kit::App) -> String {
    cx.global::<I18n>().number(n as f64, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(time: &str, thread: &str, kind: LogKind, text: &str) -> LogLine {
        LogLine::new(time, kind, thread, text)
    }

    #[test]
    fn click_selects_one_line_and_shift_extends() {
        let sel = click_selection(None, 4, false);
        assert_eq!(sel, LineSelection::single(4));
        // Shift without a selection behaves like a plain click.
        assert_eq!(click_selection(None, 7, true), LineSelection::single(7));
        let ext = click_selection(Some(sel), 1, true);
        assert_eq!(ext.range(), 1..=4);
        assert!(ext.contains(2) && !ext.contains(5));
        // A plain click replaces the selection.
        assert_eq!(click_selection(Some(ext), 9, false), LineSelection::single(9));
    }

    #[test]
    fn drag_keeps_the_anchor() {
        let sel = LineSelection::single(3).extend_to(8).extend_to(6);
        assert_eq!(sel.anchor, 3);
        assert_eq!(sel.range(), 3..=6);
        let up = LineSelection::single(3).extend_to(0);
        assert_eq!(up.range(), 0..=3);
    }

    #[test]
    fn select_all_and_clamp() {
        assert_eq!(LineSelection::all(0), None);
        assert_eq!(LineSelection::all(5).map(|s| s.range()), Some(0..=4));
        let sel = LineSelection { anchor: 2, head: 9 };
        assert_eq!(sel.clamp(5).map(|s| s.range()), Some(2..=4));
        assert_eq!(sel.clamp(2), None, "the selection is past the end");
        assert_eq!(sel.clamp(0), None);
    }

    #[test]
    fn formats_lines_like_the_game_log() {
        let l = line("12:00:01", "Render thread", LogKind::Warn, "Missing texture");
        assert_eq!(format_line(&l, &l.text), "[12:00:01] [Render thread/WARN]: Missing texture");
        // Stack trace continuation lines are copied verbatim.
        let cont = line("", "", LogKind::Error, "\tat net.minecraft.Main.main(Main.java:1)");
        assert_eq!(format_line(&cont, &cont.text), "\tat net.minecraft.Main.main(Main.java:1)");
    }

    #[test]
    fn selection_text_joins_the_range() {
        let lines = vec![
            line("10:00:00", "main", LogKind::Info, "a"),
            line("10:00:01", "main", LogKind::Error, "b"),
            line("", "", LogKind::Error, "  at x"),
            line("10:00:02", "main", LogKind::Info, "c"),
        ];
        let text = |l: &LogLine| l.text.clone();
        assert_eq!(lines_text(&lines, 1..=2, text), "[10:00:01] [main/ERROR]: b\n  at x");
        let sel = LineSelection { anchor: 3, head: 3 };
        assert_eq!(lines_text(&lines, sel.range(), text), "[10:00:02] [main/INFO]: c");
        // Out-of-range ends are clamped; an empty console copies nothing.
        assert_eq!(lines_text(&lines, 3..=usize::MAX, text), "[10:00:02] [main/INFO]: c");
        assert_eq!(lines_text(&lines, 9..=12, text), "");
        assert_eq!(lines_text(&[], 0..=0, text), "");
        // Localized launcher lines go through the resolver.
        assert_eq!(lines_text(&lines, 0..=0, |_| "translated".into()), "[10:00:00] [main/INFO]: translated");
    }
}
