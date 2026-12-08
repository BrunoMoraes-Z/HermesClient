//! The server console shared by the panel server page and the local server page: a virtual list
//! of parsed lines with level badges, text/level filters, mouse selection, copy, follow/pause,
//! "Jump to latest", and the command input with history and completion.
//!
//! A page entity owns a [`ConsoleBuf`] and implements [`ConsoleHost`]; the render helpers here
//! draw the toolbar, the log box and the input row for any host.

use std::collections::VecDeque;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, FocusHandle, FollowMode, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity,
    Window, div, list, px,
};
use hermes_core::LogLevel;
use hermes_servers::log_line::{LineKind, LogLine, LogParser};
use hermes_servers::text::StyledText;

use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::server_hub::logic::{self, CommandHistory, LineLevel};
use crate::theme::colors;
use crate::ui::instance_logs::{LineSelection, click_selection};
use crate::ui::kit::activatable;
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::{icon, keycap};

pub const MAX_LINES: usize = 3000;

/// One row of a server console.
#[derive(Debug, Clone)]
pub struct PanelLine {
    /// Arrival order (stable across trimming; used to keep the virtual list in sync).
    pub(crate) seq: u64,
    /// `HH:MM:SS`: the server's own time when the line had a log prefix, else when it arrived.
    pub time: String,
    pub level: LineLevel,
    /// Continuation of the previous line (stack trace, multi-line message): drawn without its
    /// own time and badge, not counted in the WARN/ERROR chips.
    pub continuation: bool,
    pub text: StyledText,
    pub(crate) plain: String,
}

impl PanelLine {
    pub fn new(time: String, level: LineLevel, continuation: bool, text: StyledText) -> Self {
        Self { seq: 0, time, level, continuation, plain: text.plain(), text }
    }

    /// A parsed server line (prefix removed, server time and level).
    pub fn from_log(l: LogLine) -> Self {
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
    pub fn command(cmd: &str) -> Self {
        Self::new(super::clock_now(), LineLevel::Command, false, StyledText::parse(cmd))
    }

    /// A message of the panel/daemon or of Hermes itself.
    pub fn panel(msg: String) -> Self {
        let text = StyledText::parse(&hermes_servers::text::sanitize_terminal(&msg)).trim();
        Self::new(super::clock_now(), LineLevel::Panel, false, text)
    }

    pub fn plain(&self) -> &str {
        &self.plain
    }

    /// Plain text for the clipboard / saved logs: `time LEVEL message` (continuations as they
    /// are, commands as `time > command`).
    pub fn copy_text(&self) -> String {
        match (self.continuation, self.level) {
            (true, _) => self.plain.clone(),
            (false, LineLevel::Command) => format!("{} > {}", self.time, self.plain),
            (false, level) => format!("{} {} {}", self.time, level_label(level, "PANEL"), self.plain),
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

/// Badge of a level; `own` names the console's own messages (`PANEL`, `HERMES`).
pub fn level_label(level: LineLevel, own: &'static str) -> &'static str {
    match level {
        LineLevel::Info => "INFO",
        LineLevel::Warn => "WARN",
        LineLevel::Error => "ERROR",
        LineLevel::Panel => own,
        LineLevel::Command => "CMD",
    }
}

/// Filter of the console view: text query (lowercase) and level chip.
pub(crate) type ViewKey = (String, Option<LineLevel>);

pub(crate) fn matches_view(line: &PanelLine, key: &ViewKey) -> bool {
    key.1.is_none_or(|f| line.level == f) && (key.0.is_empty() || line.plain.to_lowercase().contains(&key.0))
}

/// Recently sent commands whose echo (`> command`) the server's console will print.
const MAX_PENDING_ECHOES: usize = 16;

/// The selection after `gone` rows left the top of the view (`None` when it left with them).
pub(crate) fn shift_selection(sel: LineSelection, gone: usize) -> Option<LineSelection> {
    let range = sel.range();
    if *range.end() < gone {
        return None;
    }
    Some(LineSelection { anchor: sel.anchor.saturating_sub(gone), head: sel.head.saturating_sub(gone) })
}

/// The console state of a page.
pub struct ConsoleBuf {
    pub lines: Vec<PanelLine>,
    parser: LogParser,
    next_seq: u64,
    /// `lines` filtered by the view key: the rows of the virtual list.
    pub(crate) view: Vec<PanelLine>,
    view_key: ViewKey,
    pub list: ListState,
    pub focus: FocusHandle,
    pub(crate) selection: Option<LineSelection>,
    /// The left button went down on a row and has not been released yet.
    dragging: bool,
    /// Commands sent from Hermes whose console echo is still expected (dropped when it comes).
    echoes: VecDeque<String>,
    pub(crate) copied: bool,
    copied_task: Option<Task<()>>,
    pub level_filter: Option<LineLevel>,
    pub log_filter: Entity<InputState>,
    pub input: Entity<InputState>,
    pub history: CommandHistory,
    /// Badge of the console's own messages (`PANEL`, `HERMES`).
    pub own_label: &'static str,
    /// Player names for Tab completion.
    pub players: Vec<String>,
}

/// A page entity with a console.
pub trait ConsoleHost: 'static + Sized {
    fn con(&self) -> &ConsoleBuf;
    fn con_mut(&mut self) -> &mut ConsoleBuf;
    /// Enter in the command input.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>);
}

impl ConsoleBuf {
    /// Creates the console (inputs, list) and subscribes the host to its inputs: typing in the
    /// filter redraws, Enter in the command input calls [`ConsoleHost::submit`].
    pub fn new<T: ConsoleHost>(
        own_label: &'static str,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> (Self, Vec<Subscription>) {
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
            cx.subscribe_in(&input, window, |this: &mut T, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.submit(window, cx);
                }
            }),
        ];
        // Every row is measured so the scrollbar thumb matches the content (rows wrap).
        let list = ListState::new(0, ListAlignment::Top, px(400.)).measure_all();
        list.set_follow_mode(FollowMode::Tail);
        // Scrolling changes whether "Jump to latest" shows.
        let weak = cx.entity().downgrade();
        list.set_scroll_handler(move |_, _, cx| {
            let _ = weak.update(cx, |_, cx| cx.notify());
        });
        let buf = Self {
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
            own_label,
            players: Vec::new(),
        };
        (buf, subs)
    }

    /// One raw console line from the server: terminal noise and the log prefix are parsed away;
    /// the console's echo of a command sent from Hermes is dropped (it is already shown).
    pub fn ingest(&mut self, raw: &str) {
        let Some(parsed) = self.parser.push(raw) else { return };
        self.push_parsed(parsed);
    }

    /// An already parsed line (local servers parse on their own thread).
    pub fn push_parsed(&mut self, parsed: LogLine) {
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

    /// Expects the console's echo of a command sent from Hermes (dropped when it comes).
    pub fn expect_echo(&mut self, cmd: &str) {
        self.echoes.push_back(cmd.to_owned());
        if self.echoes.len() > MAX_PENDING_ECHOES {
            self.echoes.pop_front();
        }
    }

    pub fn push_line(&mut self, mut line: PanelLine) {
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

    pub fn clear_lines(&mut self) {
        self.lines.clear();
        self.view.clear();
        self.parser.reset();
        self.selection = None;
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
    }

    /// Rebuilds the view when the filters changed.
    pub fn sync_view(&mut self, cx: &App) {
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

    pub fn jump_to_latest(&mut self) {
        self.list.set_follow_mode(FollowMode::Tail);
    }

    pub fn toggle_follow(&mut self) {
        if self.following() {
            self.list.pause_following_tail();
        } else {
            self.jump_to_latest();
        }
    }

    pub fn selection_text(&self) -> Option<String> {
        self.selection.map(|s| lines_text(&self.view, s.range()))
    }

    pub fn all_text(&self) -> String {
        lines_text(&self.view, 0..=usize::MAX)
    }

    pub fn select_all(&mut self) {
        self.selection = LineSelection::all(self.view.len());
    }

    /// WARN and ERROR counts (continuations excluded).
    pub fn counts(&self) -> (usize, usize) {
        let count = |level| self.lines.iter().filter(|l| !l.continuation && l.level == level).count();
        (count(LineLevel::Warn), count(LineLevel::Error))
    }

    /// Takes the typed command (trimmed, without the slash), clears the input and records it in
    /// the history. `None` when empty.
    pub fn take_command(&mut self, window: &mut Window, cx: &mut App) -> Option<String> {
        let text = self.input.read(cx).value().trim().trim_start_matches('/').to_owned();
        if text.is_empty() {
            return None;
        }
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        self.history.push(&text);
        Some(text)
    }

    /// ↑ / ↓ history and Tab completion in the command input. Returns whether the key was used.
    pub fn on_input_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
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
                if let Some(c) = logic::complete(&cur, &self.players, 1).into_iter().next() {
                    self.input.update(cx, |i, cx| i.set_value(format!("{} ", c.line), window, cx));
                }
                true
            }
            _ => false,
        }
    }
}

/// Writes `text` to the clipboard and shows the "Copied" feedback for a moment.
pub fn copy<T: ConsoleHost>(p: &Entity<T>, text: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    p.update(cx, |s, cx| {
        s.con_mut().copied = true;
        s.con_mut().copied_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |s, cx| {
                s.con_mut().copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    });
}

fn copy_selection<T: ConsoleHost>(p: &Entity<T>, cx: &mut App) {
    if let Some(text) = p.read(cx).con().selection_text() {
        copy(p, text, cx);
    }
}

fn copy_all<T: ConsoleHost>(p: &Entity<T>, cx: &mut App) {
    let text = p.read(cx).con().all_text();
    copy(p, text, cx);
}

/// Ctrl+A / Ctrl+C / End / Esc on the console.
fn on_console_key<T: ConsoleHost>(p: &Entity<T>, ev: &KeyDownEvent, cx: &mut App) {
    let ks = ev.keystroke.clone();
    if ks.modifiers.secondary(cx) && !ks.modifiers.alt {
        match ks.key.as_str() {
            "a" => {
                p.update(cx, |s, cx| {
                    s.con_mut().select_all();
                    cx.notify();
                });
                cx.stop_propagation();
            }
            "c" => {
                copy_selection(p, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    } else if ks.key == "end" {
        p.update(cx, |s, cx| {
            s.con_mut().jump_to_latest();
            cx.notify();
        });
    } else if ks.key == "escape" && p.read(cx).con().selection.is_some() {
        p.update(cx, |s, cx| {
            s.con_mut().selection = None;
            cx.notify();
        });
    }
}

pub fn level_badge(level: LineLevel, own: &'static str, c: &crate::theme::Palette) -> (SharedString, gpui_kit::Hsla) {
    let color = match level {
        LineLevel::Info => c.subtle,
        LineLevel::Warn => c.warning,
        LineLevel::Error => c.danger,
        LineLevel::Panel => c.accent,
        LineLevel::Command => c.text,
    };
    (level_label(level, own).into(), color)
}

/// One console row: time, level badge and the message (wrapped, colours kept). Rows are
/// selectable like the instance Logs console (click, drag, Shift+click, right-click menu).
pub fn console_row<T: ConsoleHost>(p: &Entity<T>, app: &WeakEntity<HermesApp>, i: usize, cx: &mut App) -> AnyElement {
    let c = colors(cx);
    let (line, selected, own) = {
        let s = p.read(cx).con();
        (s.view.get(i).cloned(), s.selection.is_some_and(|sel| sel.contains(i)), s.own_label)
    };
    let Some(l) = line else { return div().into_any_element() };
    let (badge, badge_color) = level_badge(l.level, own, &c);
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
                let con = s.con_mut();
                con.focus.focus(window, cx);
                con.selection = Some(click_selection(con.selection, i, ev.modifiers.shift));
                con.dragging = true;
                cx.notify();
            });
        })
        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
            p_move.update(cx, |s, cx| {
                let con = s.con_mut();
                if !con.dragging {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    con.dragging = false;
                    return;
                }
                if let Some(sel) = con.selection
                    && sel.head != i
                {
                    con.selection = Some(sel.extend_to(i));
                    cx.notify();
                }
            });
        })
        .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, window, cx| {
            let has_selection = p_right.update(cx, |s, cx| {
                let con = s.con_mut();
                con.focus.focus(window, cx);
                if !con.selection.is_some_and(|sel| sel.contains(i)) {
                    con.selection = Some(LineSelection::single(i));
                }
                cx.notify();
                con.selection.is_some()
            });
            let (p_copy, p_all, p_sel) = (p_right.clone(), p_right.clone(), p_right.clone());
            let entries = vec![
                MenuEntry::item(IconName::Copy, t(cx, "logs-menu-copy"), move |_, _, cx| copy_selection(&p_copy, cx))
                    .disabled(!has_selection),
                MenuEntry::item(IconName::ClipboardCopy, t(cx, "logs-menu-copy-all"), move |_, _, cx| {
                    copy_all(&p_all, cx)
                }),
                MenuEntry::Separator,
                MenuEntry::item(IconName::SquareDashedText, t(cx, "logs-menu-select-all"), move |_, _, cx| {
                    p_sel.update(cx, |s, cx| {
                        s.con_mut().select_all();
                        cx.notify();
                    })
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
                .w(px(52.))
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

/// A toolbar action (save, clear).
pub type LogAction = Box<dyn Fn(&mut App) + 'static>;

/// The toolbar: filter, WARN/ERROR chips, live state, pause/copy/save/clear. `extra` buttons go
/// before pause (e.g. "Open folder"); `save` writes the log; `clear` empties it.
pub struct ToolbarOpts {
    pub ready: bool,
    pub live: (SharedString, gpui_kit::Hsla),
    pub extra: Vec<AnyElement>,
    pub save: Option<LogAction>,
    pub clear: Option<LogAction>,
}

pub fn toolbar<T: ConsoleHost>(
    p: &Entity<T>,
    opts: ToolbarOpts,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> Div {
    let c = colors(cx);
    let narrow = f32::from(window.viewport_size().width) < 1200.;
    let (level_filter, following, copied, filter_input) = {
        let s = p.read(cx).con();
        (s.level_filter, s.following(), s.copied, s.log_filter.clone())
    };
    let (warns, errors) = p.read(cx).con().counts();
    let ready = opts.ready;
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
                    let con = s.con_mut();
                    con.level_filter = if con.level_filter == Some(level) { None } else { Some(level) };
                    cx.notify();
                })
            },
        )
    };
    let (p1, p2) = (p.clone(), p.clone());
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
            match p2.read(cx).con().selection_text() {
                Some(text) => copy(&p2, text, cx),
                None => copy_all(&p2, cx),
            }
        })
        .into_any_element()
    };
    let live_label = opts.live;
    let save = opts.save;
    let clear = opts.clear;
    div()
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
                    move |_, _, cx| {
                        p1.update(cx, |s, cx| {
                            s.con_mut().toggle_follow();
                            cx.notify();
                        })
                    },
                )
                .when(!following, |d| d.bg(c.surface3)),
            )
            .child(copy_button)
            .children(opts.extra)
            .when_some(save, |d, save| {
                d.child(super::icon_btn(
                    "hub-log-save",
                    IconName::Download,
                    t(cx, "hub-save-log"),
                    cx,
                    move |_, _, cx| save(cx),
                ))
            })
            .when_some(clear, |d, clear| {
                d.child(super::icon_btn(
                    "hub-log-clear",
                    IconName::Eraser,
                    t(cx, "hub-clear-log"),
                    cx,
                    move |_, _, cx| clear(cx),
                ))
            })
        })
}

/// The log box (virtual list, scrollbar, "Jump to latest"). `placeholder` replaces it while the
/// console is not ready.
pub fn log_box<T: ConsoleHost>(p: &Entity<T>, placeholder: Option<AnyElement>, cx: &mut Context<HermesApp>) -> Div {
    let c = colors(cx);
    p.update(cx, |s, cx| s.con_mut().sync_view(cx));
    let (following, focus, list_state, view_len) = {
        let s = p.read(cx).con();
        (s.following(), s.focus.clone(), s.list.clone(), s.view.len())
    };
    let at_end = list_state.is_scrolled_to_end() != Some(false);
    let show_jump = !following && view_len > 0 && !at_end;
    let log: AnyElement = if let Some(ph) = placeholder {
        ph
    } else {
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
            .on_key_down(move |ev: &KeyDownEvent, _, cx| on_console_key(&p_key, ev, cx))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| p_up.update(cx, |s, _| s.con_mut().dragging = false))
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
                        .on_click(move |_, _, cx| {
                            p_jump.update(cx, |s, cx| {
                                s.con_mut().jump_to_latest();
                                cx.notify();
                            })
                        }),
                )
            })
            .into_any_element()
    };
    div()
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
}

/// The command input row. `disabled_text` replaces the input while commands cannot be sent.
pub fn input_row<T: ConsoleHost>(
    p: &Entity<T>,
    disabled_text: Option<SharedString>,
    cx: &mut Context<HermesApp>,
) -> gpui_kit::Stateful<Div> {
    let c = colors(cx);
    let ready = disabled_text.is_none();
    let input = p.read(cx).con().input.clone();
    let p_key = p.clone();
    div()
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
        .child(match disabled_text {
            None => div().flex_1().min_w_0().child(Input::new(&input).appearance(false)).into_any_element(),
            Some(text) => div().flex_1().text_color(c.subtle).child(text).into_any_element(),
        })
        .when(ready, |d| {
            d.child(keycap("↑", &c))
                .child(div().flex_none().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-history-short")))
                .child(keycap("Tab", &c))
                .child(div().flex_none().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-complete")))
                .child(keycap("Enter", &c))
                .child(div().flex_none().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-hint-send")))
        })
        .capture_key_down(move |ev: &KeyDownEvent, w, cx| {
            if p_key.update(cx, |s, cx| s.con_mut().on_input_key(ev, w, cx)) {
                cx.stop_propagation();
            }
        })
}

/// "N lines selected" under the log.
pub fn selection_footer<T: ConsoleHost>(p: &Entity<T>, cx: &App) -> Option<Div> {
    let c = colors(cx);
    let sel = p.read(cx).con().selection?;
    (sel.range().count() > 1).then(|| {
        div().flex_none().text_size(px(12.)).text_color(c.subtle).child(ta(
            cx,
            "logs-selected-count",
            crate::args![("count", sel.range().count() as i64)],
        ))
    })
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
    fn own_label_names_hermes_messages() {
        assert_eq!(level_label(LineLevel::Panel, "HERMES"), "HERMES");
        assert_eq!(level_label(LineLevel::Warn, "HERMES"), "WARN");
    }
}
