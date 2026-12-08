//! MOTD editor of a local server (frame 47): visual / `§` code modes, the 16-colour palette and
//! the formats (bold, italic, underline, strikethrough, obfuscated, reset) applied to the
//! selection, the 2-line limit with a width counter per line, a Minecraft-style multiplayer
//! preview (server icon, name, players, ping bars) and the raw `§` code. "Apply" writes the value
//! into the Properties form through [`hermes_local_servers::motd::to_legacy`] (the properties
//! writer stores `§` as `§`, so it is safe in every version).
//!
//! The visual editor keeps one style per character ([`MotdDoc`]); the text box edits the plain
//! text and the styles follow the edits (typed characters take the style of the character before
//! them). Colours in the preview are the game's own (`NamedColor::rgb`), not theme colours: the
//! preview imitates the game.

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FontWeight, Hsla, Image, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, px,
};
use hermes_core::InstanceId;
use hermes_local_servers::motd::{self, NamedColor, Span, StyledText, TextColor, TextStyle};

use super::LocalServerHandle;
use super::properties::{PropsState, server_icon_el};
use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::theme::colors;
use crate::ui::kit::{activatable, segmented};
use crate::ui::server_hub::{btn, icon_btn};
use crate::ui::widgets::{ButtonKind, icon, keycap};

// ---------------------------------------------------------------------------
// Editor model (pure, unit tested)

/// A text format toggled on the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Obfuscated,
}

impl Format {
    pub const ALL: [Format; 5] =
        [Format::Bold, Format::Italic, Format::Underline, Format::Strikethrough, Format::Obfuscated];

    pub fn code(self) -> char {
        match self {
            Format::Bold => 'l',
            Format::Italic => 'o',
            Format::Underline => 'n',
            Format::Strikethrough => 'm',
            Format::Obfuscated => 'k',
        }
    }

    fn get(self, s: &TextStyle) -> bool {
        match self {
            Format::Bold => s.bold,
            Format::Italic => s.italic,
            Format::Underline => s.underlined,
            Format::Strikethrough => s.strikethrough,
            Format::Obfuscated => s.obfuscated,
        }
    }

    fn set(self, s: &mut TextStyle, on: bool) {
        match self {
            Format::Bold => s.bold = on,
            Format::Italic => s.italic = on,
            Format::Underline => s.underlined = on,
            Format::Strikethrough => s.strikethrough = on,
            Format::Obfuscated => s.obfuscated = on,
        }
    }

    fn icon(self) -> IconName {
        match self {
            Format::Bold => IconName::Bold,
            Format::Italic => IconName::Italic,
            Format::Underline => IconName::Underline,
            Format::Strikethrough => IconName::Strikethrough,
            Format::Obfuscated => IconName::WandSparkles,
        }
    }

    fn label_id(self) -> &'static str {
        match self {
            Format::Bold => "local-motd-bold",
            Format::Italic => "local-motd-italic",
            Format::Underline => "local-motd-underline",
            Format::Strikethrough => "local-motd-strikethrough",
            Format::Obfuscated => "local-motd-obfuscated",
        }
    }
}

/// The 16 legacy colours in code order (`0`–`f`).
pub fn palette() -> Vec<(char, NamedColor)> {
    "0123456789abcdef".chars().filter_map(|c| NamedColor::from_code(c).map(|n| (c, n))).collect()
}

/// Legacy code of a named colour.
pub fn color_code(n: NamedColor) -> char {
    palette().into_iter().find(|(_, c)| *c == n).map(|(k, _)| k).unwrap_or('f')
}

/// The MOTD as characters with their style.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MotdDoc {
    pub chars: Vec<(char, TextStyle)>,
}

impl MotdDoc {
    /// From a raw `§`-coded value (extra lines and control characters dropped).
    pub fn from_legacy(raw: &str) -> Self {
        let text = motd::parse(&motd::normalize(raw));
        let chars = text.spans.iter().flat_map(|s| s.text.chars().map(move |c| (c, s.style))).collect();
        Self { chars }
    }

    pub fn spans(&self) -> Vec<Span> {
        let mut out: Vec<Span> = Vec::new();
        for (c, st) in &self.chars {
            match out.last_mut() {
                Some(last) if last.style == *st => last.text.push(*c),
                _ => out.push(Span { text: c.to_string(), style: *st }),
            }
        }
        out
    }

    pub fn styled(&self) -> StyledText {
        StyledText { spans: self.spans() }
    }

    /// The value to store (`§` codes, at most two lines).
    pub fn to_legacy(&self) -> String {
        motd::from_spans(self.spans())
    }

    pub fn plain(&self) -> String {
        self.chars.iter().map(|(c, _)| *c).collect()
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    fn clamp(&self, r: Range<usize>) -> Range<usize> {
        let end = r.end.min(self.chars.len());
        r.start.min(end)..end
    }

    /// Sets the colour of the characters in `range` (char indices; line breaks keep theirs).
    pub fn set_color(&mut self, range: Range<usize>, color: Option<NamedColor>) {
        let r = self.clamp(range);
        for (c, st) in &mut self.chars[r] {
            if *c != '\n' {
                st.color = color.map(TextColor::Named);
            }
        }
    }

    /// Turns `f` on for the whole range, or off when every character already has it.
    pub fn toggle(&mut self, range: Range<usize>, f: Format) {
        let r = self.clamp(range);
        let targets: Vec<usize> = r.filter(|i| self.chars[*i].0 != '\n').collect();
        if targets.is_empty() {
            return;
        }
        let all_on = targets.iter().all(|i| f.get(&self.chars[*i].1));
        for i in targets {
            f.set(&mut self.chars[i].1, !all_on);
        }
    }

    /// Clears colour and formats (`§r`).
    pub fn reset(&mut self, range: Range<usize>) {
        let r = self.clamp(range);
        for (_, st) in &mut self.chars[r] {
            *st = TextStyle::default();
        }
    }

    /// Follows an edit of the plain text: the common prefix and suffix keep their styles,
    /// inserted characters take the style of the character before them (or after, at the start).
    pub fn sync_plain(&mut self, new_text: &str) {
        let new: Vec<char> = new_text.chars().collect();
        let old = &self.chars;
        let prefix = old.iter().zip(&new).take_while(|((a, _), b)| a == *b).count();
        let max_suffix = old.len().min(new.len()) - prefix;
        let suffix = old.iter().rev().zip(new.iter().rev()).take(max_suffix).take_while(|((a, _), b)| a == *b).count();
        let inherit = if prefix > 0 {
            old[prefix - 1].1
        } else {
            old.get(old.len() - suffix).map(|(_, s)| *s).or_else(|| old.first().map(|(_, s)| *s)).unwrap_or_default()
        };
        let mut chars: Vec<(char, TextStyle)> = old[..prefix].to_vec();
        chars.extend(new[prefix..new.len() - suffix].iter().map(|c| (*c, inherit)));
        chars.extend_from_slice(&old[old.len() - suffix..]);
        self.chars = chars;
    }

    /// Visible width of each line.
    pub fn line_widths(&self) -> Vec<usize> {
        self.plain().split('\n').map(|l| l.chars().count()).collect()
    }

    /// The common colour and formats of `range` (for the "Selection: §e yellow + §o italic" hint).
    pub fn summary(&self, range: Range<usize>) -> (Option<Option<NamedColor>>, Vec<Format>) {
        let r = self.clamp(range);
        let styles: Vec<TextStyle> = self.chars[r].iter().filter(|(c, _)| *c != '\n').map(|(_, s)| *s).collect();
        let Some(first) = styles.first() else { return (None, Vec::new()) };
        let named = |s: &TextStyle| match s.color {
            Some(TextColor::Named(n)) => Some(n),
            _ => None,
        };
        let color = styles.iter().all(|s| named(s) == named(first)).then(|| named(first));
        let formats = Format::ALL.into_iter().filter(|f| styles.iter().all(|s| f.get(s))).collect();
        (color, formats)
    }
}

/// Char range of a UTF-8 byte range of `text` (input selections are byte offsets).
pub fn char_range(text: &str, bytes: Range<usize>) -> Range<usize> {
    let to_char = |b: usize| {
        let b = b.min(text.len());
        let b = (0..=b).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
        text[..b].chars().count()
    };
    let (a, b) = (to_char(bytes.start), to_char(bytes.end));
    a.min(b)..a.max(b)
}

/// Keeps at most two lines (Enter on the second line does nothing).
pub fn limit_lines(text: &str) -> Option<String> {
    let n = motd::normalize(text);
    (n != text).then_some(n)
}

// ---------------------------------------------------------------------------
// Screen state

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Visual,
    Code,
}

pub struct MotdState {
    pub open: bool,
    pub server: Option<InstanceId>,
    pub doc: MotdDoc,
    pub mode: Mode,
    pub visual: Entity<TextareaState>,
    pub code: Entity<TextareaState>,
    /// Last selection of the visual box (char indices), kept when focus moves to the palette.
    pub selection: Range<usize>,
    pub code_error: Option<SharedString>,
    /// Set when the boxes must be refilled from [`MotdState::doc`] on the next render.
    pending_fill: bool,
    /// New value for the code box after a palette/format change.
    code_value: Option<String>,
    _subs: Vec<Subscription>,
}

impl MotdState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let visual = cx.new(|cx| TextareaState::new(window, cx).rows(2));
        let code = cx.new(|cx| TextareaState::new(window, cx).rows(2));
        let subs = vec![
            cx.subscribe(&visual, |s, inp, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) && s.mode == Mode::Visual {
                    let v = inp.read(cx).value().to_string();
                    if limit_lines(&v).is_some() {
                        s.pending_fill = true;
                    }
                    s.doc.sync_plain(&motd::normalize(&v));
                    cx.notify();
                }
            }),
            cx.subscribe(&code, |s, inp, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) && s.mode == Mode::Code {
                    let raw = inp.read(cx).value().to_string();
                    s.code_error = motd::validate(&raw)
                        .err()
                        .map(|e| cx.global::<I18n>().message(&hermes_core::Localize::message(&e)).into());
                    s.doc = MotdDoc::from_legacy(&raw);
                    cx.notify();
                }
            }),
        ];
        Self {
            open: false,
            server: None,
            doc: MotdDoc::default(),
            mode: Mode::Visual,
            visual,
            code,
            selection: 0..0,
            code_error: None,
            pending_fill: false,
            code_value: None,
            _subs: subs,
        }
    }

    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pending_fill {
            return;
        }
        self.pending_fill = false;
        let plain = self.doc.plain();
        let legacy = self.doc.to_legacy();
        self.visual.update(cx, |i, cx| i.set_value(plain, window, cx));
        self.code.update(cx, |i, cx| i.set_value(legacy, window, cx));
    }

    /// Selection of the visual box (char indices), remembered while it has focus.
    fn current_selection(&mut self, cx: &App) -> Range<usize> {
        let st = self.visual.read(cx);
        let text = st.value().to_string();
        let r = char_range(&text, st.selected_range());
        if r.start != r.end {
            self.selection = r.clone();
        }
        self.selection.clone()
    }

    fn edit(&mut self, f: impl FnOnce(&mut MotdDoc, Range<usize>), cx: &mut Context<Self>) {
        let mut r = self.current_selection(cx);
        if r.start == r.end {
            // Nothing selected: the whole text.
            r = 0..self.doc.len();
        }
        f(&mut self.doc, r);
        // The plain text did not change; only the code box needs the new value.
        let legacy = self.doc.to_legacy();
        self.code_value = Some(legacy);
        cx.notify();
    }
}

pub fn state(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> Entity<MotdState> {
    app.screen::<MotdState>(cx, |cx| cx.new(|cx| MotdState::new(window, cx)))
}

/// Opens the editor with the current form value.
pub fn open(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    raw: &str,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) {
    let st = state(app, window, cx);
    let raw = raw.to_owned();
    let id = server.id.clone();
    st.update(cx, |s, cx| {
        s.open = true;
        s.server = Some(id);
        s.mode = Mode::Visual;
        s.doc = MotdDoc::from_legacy(&raw);
        s.selection = 0..0;
        s.code_error = None;
        s.pending_fill = true;
        s.fill(window, cx);
        cx.notify();
    });
}

fn close(st: &Entity<MotdState>, cx: &mut App) {
    st.update(cx, |s, cx| {
        s.open = false;
        cx.notify();
    });
}

fn apply(app: &mut HermesApp, st: &Entity<MotdState>, cx: &mut Context<HermesApp>) {
    let value = st.read(cx).doc.to_legacy();
    if motd::validate(&value).is_err() {
        return;
    }
    if let Some(p) = app.screen_existing::<PropsState>(cx) {
        p.update(cx, |p, cx| p.set("motd", &value, cx));
    }
    close(st, cx);
}

// ---------------------------------------------------------------------------
// Rendering

fn mc_color(n: NamedColor) -> Hsla {
    let [r, g, b] = n.rgb();
    gpui_kit::rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into()
}

fn text_color(c: TextColor) -> Hsla {
    match c {
        TextColor::Named(n) => mc_color(n),
        TextColor::Rgb([r, g, b]) => gpui_kit::rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into(),
    }
}

/// Spans with the game's colours (`base` for uncoloured text), as one wrapping text element.
pub fn mc_text(text: &StyledText, base: Hsla) -> gpui_kit::StyledText {
    let mut s = String::new();
    let mut hl = Vec::new();
    for span in &text.spans {
        let start = s.len();
        s.push_str(&span.text);
        let st = span.style;
        let color = st.color.map(text_color).unwrap_or(base);
        hl.push((
            start..s.len(),
            gpui_kit::HighlightStyle {
                color: Some(if st.obfuscated { color.opacity(0.55) } else { color }),
                font_weight: st.bold.then_some(FontWeight::BOLD),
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
    gpui_kit::StyledText::new(s).with_highlights(hl)
}

/// The two MOTD lines in game colours.
fn mc_lines(raw: &str, size: f32) -> AnyElement {
    let text = motd::parse(&motd::normalize(raw));
    let gray = mc_color(NamedColor::Gray);
    let mut lines: Vec<AnyElement> = Vec::new();
    let mut cur = StyledText::default();
    let mut push = |cur: &mut StyledText| {
        lines.push(div().h(px(size + 5.)).truncate().child(mc_text(cur, gray)).into_any_element());
        *cur = StyledText::default();
    };
    for span in text.spans {
        let mut parts = span.text.split('\n').peekable();
        while let Some(p) = parts.next() {
            if !p.is_empty() {
                cur.spans.push(Span { text: p.to_owned(), style: span.style });
            }
            if parts.peek().is_some() {
                push(&mut cur);
            }
        }
    }
    push(&mut cur);
    div().flex().flex_col().text_size(px(size)).children(lines).into_any_element()
}

/// MOTD cell of the Properties form: the server list preview + "Edit MOTD…".
pub fn motd_row(
    st: &Entity<PropsState>,
    server: &LocalServerHandle,
    value: &str,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let name = server.name(cx);
    let icon_img = st.read(cx).server_icon.clone();
    let raw = value.to_owned();
    let server2 = server.clone();
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(10.))
                .p(px(8.))
                .rounded(px(8.))
                .bg(mc_color(NamedColor::Black))
                .border_1()
                .border_color(c.border)
                .child(server_icon_el(icon_img, 36., cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(12.)).text_color(mc_color(NamedColor::White)).truncate().child(name))
                        .child(mc_lines(value, 12.)),
                ),
        )
        .child(btn(
            "local-props-edit-motd",
            ButtonKind::Secondary,
            Some(IconName::Palette),
            t(cx, "local-motd-edit"),
            cx,
            move |app, window, cx| open(app, &server2, &raw, window, cx),
        ))
        .into_any_element()
}

fn ping_bars(n: usize) -> AnyElement {
    let green = mc_color(NamedColor::Green);
    let off = mc_color(NamedColor::DarkGray);
    div()
        .flex()
        .items_end()
        .gap(px(1.))
        .h(px(12.))
        .children((0..5).map(|i| div().w(px(2.)).h(px(4. + 2. * i as f32)).bg(if i < n { green } else { off })))
        .into_any_element()
}

/// The modal over the Properties tab (`None` when closed or for another server).
pub fn render(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> Option<AnyElement> {
    let st = app.screen_existing::<MotdState>(cx)?;
    if !st.read(cx).open || st.read(cx).server.as_ref() != Some(&server.id) {
        return None;
    }
    st.update(cx, |s, cx| {
        if let Some(v) = s.code_value.take() {
            s.code.update(cx, |i, cx| i.set_value(v, window, cx));
        }
        s.fill(window, cx);
    });
    let c = colors(cx);
    let (doc, mode, visual, code, code_error) = {
        let s = st.read(cx);
        (s.doc.clone(), s.mode, s.visual.clone(), s.code.clone(), s.code_error.clone())
    };
    let selection = st.update(cx, |s, cx| s.current_selection(cx));
    let legacy = doc.to_legacy();
    let widths = doc.line_widths();
    let name = server.name(cx);
    let icon_img: Option<Arc<Image>> =
        app.screen_existing::<PropsState>(cx).and_then(|p| p.read(cx).server_icon.clone());
    let (players, max_players) = {
        let online = server.model.read(cx).runtime(&server.id).map(|r| r.players.len()).unwrap_or(0);
        let max = app
            .screen_existing::<PropsState>(cx)
            .and_then(|p| p.read(cx).form.as_ref().map(|f| f.value("max-players", &p.read(cx).game)))
            .unwrap_or_else(|| "20".into());
        (online, max)
    };

    // Header.
    let st_x = st.clone();
    let header = div()
        .flex()
        .items_start()
        .gap(px(10.))
        .px(px(20.))
        .py(px(16.))
        .border_b_1()
        .border_color(c.border)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-motd-title")))
                .child(
                    div().text_size(px(12.)).text_color(c.muted).child(SharedString::from(format!("{name} · motd"))),
                ),
        )
        .child(keycap("Esc", &c))
        .child(icon_btn("local-motd-close", IconName::X, t(cx, "local-close"), cx, move |_, _, cx| close(&st_x, cx)));

    // Mode + hint.
    let st_mode = st.clone();
    let mode_row = div()
        .flex()
        .items_center()
        .child(segmented(
            "local-motd-mode",
            vec![
                (t(cx, "local-motd-visual"), mode == Mode::Visual, true),
                (t(cx, "local-motd-code"), mode == Mode::Code, true),
            ],
            false,
            cx,
            move |_, i, window, cx| {
                st_mode.update(cx, |s, cx| {
                    s.mode = if i == 0 { Mode::Visual } else { Mode::Code };
                    s.pending_fill = true;
                    s.fill(window, cx);
                    cx.notify();
                })
            },
        ))
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(c.muted)
                .child(icon(IconName::Info, 13., c.muted))
                .child(t(cx, "local-motd-limit")),
        );

    // Palette and formats (visual mode).
    let mut swatches: Vec<AnyElement> = Vec::new();
    for (i, (code_ch, color)) in palette().into_iter().enumerate() {
        let st2 = st.clone();
        let el = div()
            .id(("local-motd-color", i))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.))
            .cursor_pointer()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .child(div().size(px(20.)).rounded(px(4.)).bg(mc_color(color)).border_1().border_color(c.border_strong))
            .child(div().text_size(px(10.)).text_color(c.subtle).child(code_ch.to_string()));
        swatches.push(
            activatable(el, cx, move |_, _, cx| st2.update(cx, |s, cx| s.edit(|d, r| d.set_color(r, Some(color)), cx)))
                .into_any_element(),
        );
    }
    let (_, active_formats) = doc.summary(selection.clone());
    let mut fmt_btns: Vec<AnyElement> = Vec::new();
    for (i, f) in Format::ALL.into_iter().enumerate() {
        let st2 = st.clone();
        let on = active_formats.contains(&f);
        let el = div()
            .id(("local-motd-format", i))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.))
            .cursor_pointer()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(24.))
                    .rounded(px(6.))
                    .bg(if on { c.accent_soft } else { c.surface2 })
                    .border_1()
                    .border_color(if on { c.accent } else { c.border })
                    .child(icon(f.icon(), 13., if on { c.accent } else { c.text })),
            )
            .child(div().text_size(px(10.)).text_color(c.subtle).child(f.code().to_string()))
            .tooltip({
                let tip = t(cx, f.label_id());
                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
            });
        fmt_btns.push(
            activatable(el, cx, move |_, _, cx| st2.update(cx, |s, cx| s.edit(|d, r| d.toggle(r, f), cx)))
                .into_any_element(),
        );
    }
    let st_reset = st.clone();
    let reset_el = div()
        .id("local-motd-reset")
        .flex()
        .flex_col()
        .items_center()
        .gap(px(2.))
        .cursor_pointer()
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(6.))
                .bg(c.surface2)
                .border_1()
                .border_color(c.border)
                .child(icon(IconName::RemoveFormatting, 13., c.text)),
        )
        .child(div().text_size(px(10.)).text_color(c.subtle).child("r"));
    fmt_btns.push(
        activatable(reset_el, cx, move |_, _, cx| st_reset.update(cx, |s, cx| s.edit(|d, r| d.reset(r), cx)))
            .into_any_element(),
    );
    let toolbar = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(10.))
        .bg(c.bg)
        .border_1()
        .border_color(c.border)
        .children(swatches)
        .child(div().w(px(1.)).h(px(28.)).mx(px(6.)).bg(c.border))
        .children(fmt_btns);

    // Editor box with per-line counters.
    let counters =
        div().flex().flex_col().gap(px(6.)).pt(px(8.)).children(widths.iter().take(motd::MAX_LINES).map(|w| {
            let over = *w > motd::RECOMMENDED_LINE_WIDTH;
            div()
                .text_size(px(11.))
                .text_color(if over { c.warning } else { c.subtle })
                .child(SharedString::from(format!("{w}/{}", motd::RECOMMENDED_LINE_WIDTH)))
        }));
    let editor_box = div()
        .flex()
        .items_start()
        .gap(px(10.))
        .p(px(4.))
        .rounded(px(10.))
        .border_1()
        .border_color(c.accent)
        .bg(c.bg)
        .child(div().flex_1().child(match mode {
            Mode::Visual => Textarea::new(&visual).h(px(64.)).appearance(false).into_any_element(),
            Mode::Code => Textarea::new(&code).h(px(64.)).appearance(false).into_any_element(),
        }))
        .child(counters);

    // Multiplayer preview.
    let preview = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(cx, "local-motd-preview")),
                )
                .child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-motd-preview-note"))),
        )
        .child(
            div()
                .flex()
                .justify_center()
                .py(px(10.))
                .rounded(px(10.))
                .bg(mc_color(NamedColor::Black).opacity(0.85))
                .border_1()
                .border_color(c.border)
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .w(px(560.))
                        .p(px(3.))
                        .border_1()
                        .border_color(mc_color(NamedColor::Gray))
                        .child(server_icon_el(icon_img, 64., cx))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .truncate()
                                                .text_size(px(13.))
                                                .text_color(mc_color(NamedColor::White))
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(mc_color(NamedColor::Gray))
                                                .child(SharedString::from(format!("{players} / {max_players}"))),
                                        )
                                        .child(ping_bars(5)),
                                )
                                .child(mc_lines(&legacy, 14.)),
                        ),
                ),
        );

    // Raw code.
    let legacy_copy = legacy.clone();
    let code_view = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .items_center()
                .child(
                    div().flex_1().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-motd-raw")),
                )
                .child(btn(
                    "local-motd-copy",
                    ButtonKind::Ghost,
                    Some(IconName::Copy),
                    t(cx, "local-motd-copy"),
                    cx,
                    move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(legacy_copy.clone())),
                )),
        )
        .child(
            div()
                .p(px(10.))
                .rounded(px(8.))
                .bg(c.bg)
                .border_1()
                .border_color(c.border)
                .child(crate::ui::kit::mono(SharedString::from(legacy.clone()), cx)),
        )
        .when_some(code_error, |d, e| d.child(div().text_size(px(12.)).text_color(c.danger).child(e)))
        .child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-motd-raw-note")));

    // Footer.
    let (sel_color, sel_formats) = doc.summary(selection);
    let mut parts: Vec<String> = Vec::new();
    if let Some(Some(n)) = sel_color {
        parts.push(format!("§{} {}", color_code(n), t(cx, &format!("local-motd-color-{}", color_code(n)))));
    }
    for f in sel_formats {
        parts.push(format!("§{} {}", f.code(), t(cx, f.label_id()).to_lowercase()));
    }
    let sel_text: SharedString = if parts.is_empty() {
        SharedString::default()
    } else {
        ta(cx, "local-motd-selection", crate::args![("styles", parts.join(" + "))])
    };
    let st_default = st.clone();
    let st_cancel = st.clone();
    let st_apply = st.clone();
    let valid = motd::validate(&legacy).is_ok();
    let footer = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(20.))
        .py(px(14.))
        .border_t_1()
        .border_color(c.border)
        .child(btn(
            "local-motd-default",
            ButtonKind::Ghost,
            Some(IconName::RotateCcw),
            t(cx, "local-motd-default"),
            cx,
            move |_, window, cx| {
                st_default.update(cx, |s, cx| {
                    s.doc = MotdDoc::from_legacy("A Minecraft Server");
                    s.pending_fill = true;
                    s.fill(window, cx);
                    cx.notify();
                })
            },
        ))
        .child(div().flex_1())
        .child(div().text_size(px(12.)).text_color(c.subtle).child(sel_text))
        .child(btn("local-motd-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), cx, move |_, _, cx| {
            close(&st_cancel, cx)
        }))
        .child(if valid {
            btn(
                "local-motd-apply",
                ButtonKind::Primary,
                Some(IconName::Check),
                t(cx, "local-motd-apply"),
                cx,
                move |app, _, cx| apply(app, &st_apply, cx),
            )
            .child(keycap("Ctrl Enter", &c))
            .into_any_element()
        } else {
            crate::ui::server_hub::btn_disabled(
                "local-motd-apply-off",
                Some(IconName::Check),
                t(cx, "local-motd-apply"),
                cx,
            )
            .into_any_element()
        });

    let st_keys = st.clone();
    let body = div()
        .id("local-motd-body")
        .flex()
        .flex_col()
        .on_key_down(cx.listener(move |app, ev: &KeyDownEvent, _, cx| {
            let k = &ev.keystroke;
            if k.key == "escape" {
                cx.stop_propagation();
                close(&st_keys, cx);
            } else if k.key == "enter" && k.modifiers.control {
                cx.stop_propagation();
                apply(app, &st_keys, cx);
            }
        }))
        .flex_1()
        .min_h_0()
        .child(header.flex_none())
        .child(
            div()
                .id("local-motd-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .gap(px(14.))
                .px(px(20.))
                .py(px(16.))
                .child(mode_row)
                .when(mode == Mode::Visual, |d| d.child(toolbar))
                .child(editor_box)
                .child(preview)
                .child(code_view),
        )
        .child(footer.flex_none());
    let st_scrim = st.clone();
    Some(
        div()
            .id("local-motd-modal")
            .absolute()
            .inset_0()
            .p(px(16.))
            .bg(c.overlay)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_click(move |_, _, cx| close(&st_scrim, cx))
            .child(
                div()
                    .id("local-motd-dialog")
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .w(px(820.))
                    .max_h_full()
                    .rounded(px(14.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border_strong)
                    .overflow_hidden()
                    .child(body),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(raw: &str) -> MotdDoc {
        MotdDoc::from_legacy(raw)
    }

    #[test]
    fn round_trips_legacy_codes() {
        for raw in ["§6✦ §a§lSurvival da Família §6✦\n§7Temporada 3 · §e§onovo mapa!", "plain", "§cRed §lbold§r end"]
        {
            let d = doc(raw);
            assert_eq!(motd::parse(&d.to_legacy()), motd::parse(raw), "{raw}");
        }
        assert_eq!(doc("a\nb\nc").plain(), "a\nb", "two lines at most");
    }

    #[test]
    fn colours_and_formats_apply_to_the_selection() {
        let mut d = doc("hello world");
        d.set_color(6..11, Some(NamedColor::Yellow));
        assert_eq!(d.to_legacy(), "hello §eworld");
        d.toggle(6..11, Format::Italic);
        assert_eq!(d.to_legacy(), "hello §e§oworld");
        // Toggling again removes it (every char had it).
        d.toggle(6..11, Format::Italic);
        assert_eq!(d.to_legacy(), "hello §eworld");
        // Mixed selection: turns it on for all.
        d.toggle(4..8, Format::Bold);
        d.toggle(0..11, Format::Bold);
        assert!(d.chars.iter().all(|(_, s)| s.bold));
        d.reset(0..11);
        assert_eq!(d.to_legacy(), "hello world");
        // Out of range selections are clamped.
        d.set_color(5..999, Some(NamedColor::Red));
        assert_eq!(d.to_legacy(), "hello§c world");
    }

    #[test]
    fn line_breaks_keep_their_style() {
        let mut d = doc("ab\ncd");
        d.toggle(0..5, Format::Bold);
        assert!(!d.chars[2].1.bold);
        assert_eq!(d.line_widths(), vec![2, 2]);
    }

    #[test]
    fn typing_inherits_the_style_before_the_caret() {
        let mut d = doc("§aab§ccd");
        d.sync_plain("abXcd");
        assert_eq!(d.to_legacy(), "§aabX§ccd");
        // At the start: the style of the first char.
        d.sync_plain("Yab Xcd");
        assert_eq!(d.plain(), "Yab Xcd");
        assert_eq!(d.chars[0].1.color, Some(TextColor::Named(NamedColor::Green)));
        // Deleting keeps the rest.
        d.sync_plain("cd");
        assert_eq!(d.to_legacy(), "§ccd");
        // Empty, then typing: default style.
        d.sync_plain("");
        d.sync_plain("x");
        assert_eq!(d.to_legacy(), "x");
        // Replacing a selection in the middle.
        let mut d = doc("§aone §btwo§c three");
        d.sync_plain("one 2 three");
        assert_eq!(d.plain(), "one 2 three");
        assert_eq!(d.chars[4].1.color, Some(TextColor::Named(NamedColor::Green)));
        assert_eq!(d.chars[6].1.color, Some(TextColor::Named(NamedColor::Red)));
    }

    #[test]
    fn selection_summary_and_ranges() {
        let d = doc("§e§onovo§r x");
        let (color, formats) = d.summary(0..4);
        assert_eq!(color, Some(Some(NamedColor::Yellow)));
        assert_eq!(formats, vec![Format::Italic]);
        let (color, formats) = d.summary(0..6);
        assert_eq!(color, None, "mixed colours");
        assert!(formats.is_empty());
        assert_eq!(char_range("áb", 2..3), 1..2);
        assert_eq!(char_range("áb", std::ops::Range { start: 3, end: 0 }), 0..2, "reversed selections");
        assert_eq!(char_range("áb", 1..99), 0..2, "inside a char → its start; past the end → clamped");
        assert_eq!(limit_lines("a\nb\nc"), Some("a\nb".into()));
        assert_eq!(limit_lines("a\nb"), None);
        assert_eq!(palette().len(), 16);
        assert_eq!(color_code(NamedColor::Yellow), 'e');
    }
}
