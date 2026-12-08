//! Instance → Logs tab (prototype frame 07): virtualized console fed by the running session's log
//! stream, level filters, text filter, sandbox events highlighted, and past sessions from
//! `.minecraft/logs/`.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, UniformListScrollHandle, Window, div, point, px, uniform_list,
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
const CONSOLE_HEIGHT: f32 = 470.;

#[derive(Debug, Clone, PartialEq)]
pub enum LogSource {
    /// The running (or last finished) session of this launcher run.
    Live,
    /// A file from `.minecraft/logs/`.
    File(LogFile),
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
    pub follow: bool,
    pub query: Entity<InputState>,
    pub scroll: UniformListScrollHandle,
    filtered: Arc<Vec<LogLine>>,
    cache_key: Option<(u64, usize, String, Vec<LogKind>)>,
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
            filtered: Arc::new(Vec::new()),
            cache_key: None,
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

    fn open_file(&mut self, file: LogFile, cx: &mut Context<Self>) {
        self.source = LogSource::File(file.clone());
        self.file_lines = None;
        self.file_unsupported = false;
        self.cache_key = None;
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
                s.follow = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Filters `lines` (cached by revision/filters).
    fn filtered(&mut self, revision: u64, lines: &[LogLine], query: String) -> Arc<Vec<LogLine>> {
        let mut levels: Vec<LogKind> = self.levels.iter().copied().collect();
        levels.sort_by_key(|l| *l as u8);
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
        self.filtered = Arc::new(out);
        self.cache_key = Some(key);
        self.filtered.clone()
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
        let (follow, levels, file_unsupported) = {
            let s = st.read(cx);
            (s.follow, s.levels.clone(), s.file_unsupported)
        };
        let scroll = st.read(cx).scroll.clone();
        if follow && !filtered.is_empty() {
            scroll.scroll_to_item(filtered.len() - 1, ScrollStrategy::Bottom);
        }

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
                        st_live.update(cx, |s, cx| {
                            s.source = LogSource::Live;
                            s.follow = true;
                            s.cache_key = None;
                            cx.notify();
                        })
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
                    div()
                        .id(("log-line", i))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .h(px(LINE_HEIGHT))
                        .px(px(10.))
                        .rounded(px(4.))
                        .when_some(row_bg, |d, bg| d.bg(bg))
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
        .h(px(CONSOLE_HEIGHT - 20.))
        .w_full()
        .font_family(mono)
        .text_size(px(12.));

        let st_follow = st.clone();
        let copy_lines = filtered.clone();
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
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(28.))
            .py(px(18.))
            .child(
                div()
                    .flex()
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
                                    s.follow = !s.follow;
                                    cx.notify();
                                })
                            }),
                    )
                    .child(
                        icon_button("logs-copy", IconName::Copy, 30., false, cx)
                            .tooltip({
                                let tip = t(cx, "logs-copy");
                                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                            })
                            .on_click(move |_, _, cx| {
                                let text = copy_lines
                                    .iter()
                                    .map(|l| format!("[{}] [{}/{}]: {}", l.time, l.thread, l.kind.label(), l.text))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }),
                    )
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
            .child(
                div()
                    .h(px(CONSOLE_HEIGHT))
                    .p(px(10.))
                    .rounded(px(12.))
                    .bg(c.rail)
                    .border_1()
                    .border_color(c.border)
                    .map(|d| match empty_text {
                        Some(text) => d.child(div().p(px(10.)).text_color(c.muted).child(text)),
                        None => d.child(console),
                    }),
            )
            .child(
                div()
                    .flex()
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
