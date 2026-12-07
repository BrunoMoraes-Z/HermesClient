//! Root view: shell (rail + top bar), router with history, overlays and keyboard shortcuts.

use std::collections::{BTreeSet, HashSet};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use hermes_core::{Locale, LoaderKind};

use crate::i18n::{I18n, t};
use crate::mock;
use crate::model::*;
use crate::theme::colors;

gpui_kit::actions!(
    hermes,
    [OpenPalette, NewInstance, OpenSettings, GoBack, GoForward, Dismiss]
);

/// Context name of the shell's key bindings.
const SHELL_CONTEXT: &str = "HermesShell";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-k", OpenPalette, None),
        KeyBinding::new("ctrl-n", NewInstance, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("alt-left", GoBack, None),
        KeyBinding::new("alt-right", GoForward, None),
        KeyBinding::new("escape", Dismiss, Some(SHELL_CONTEXT)),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceTab {
    Content,
    Worlds,
    Servers,
    Controls,
    Logs,
    Settings,
}

impl InstanceTab {
    pub const ALL: [InstanceTab; 6] = [
        InstanceTab::Content,
        InstanceTab::Worlds,
        InstanceTab::Servers,
        InstanceTab::Controls,
        InstanceTab::Logs,
        InstanceTab::Settings,
    ];

    pub fn label_id(self) -> &'static str {
        match self {
            InstanceTab::Content => "instance-tab-content",
            InstanceTab::Worlds => "instance-tab-worlds",
            InstanceTab::Servers => "instance-tab-servers",
            InstanceTab::Controls => "instance-tab-controls",
            InstanceTab::Logs => "instance-tab-logs",
            InstanceTab::Settings => "instance-tab-settings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Java,
    Sandbox,
    Downloads,
    Accounts,
    Shortcuts,
    Advanced,
    About,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 8] = [
        SettingsSection::Appearance,
        SettingsSection::Java,
        SettingsSection::Sandbox,
        SettingsSection::Downloads,
        SettingsSection::Accounts,
        SettingsSection::Shortcuts,
        SettingsSection::Advanced,
        SettingsSection::About,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Library,
    Instance { id: String, tab: InstanceTab },
    Discover,
    Skins,
    Settings(SettingsSection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    None,
    Palette,
    Tasks,
    NewInstance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentKind {
    Mods,
    ResourcePacks,
    Shaders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModFilter {
    All,
    Updates,
    Disabled,
    Alerts,
}

/// Navigation history (back/forward stacks).
#[derive(Debug, Clone)]
pub struct History {
    pub current: Route,
    back: Vec<Route>,
    forward: Vec<Route>,
}

impl History {
    pub fn new(start: Route) -> Self {
        Self { current: start, back: Vec::new(), forward: Vec::new() }
    }

    pub fn push(&mut self, route: Route) {
        if route == self.current {
            return;
        }
        let prev = std::mem::replace(&mut self.current, route);
        self.back.push(prev);
        self.forward.clear();
    }

    /// Changes the current route without a history entry (tabs, sections).
    pub fn replace(&mut self, route: Route) {
        self.current = route;
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn back(&mut self) -> bool {
        match self.back.pop() {
            Some(r) => {
                let cur = std::mem::replace(&mut self.current, r);
                self.forward.push(cur);
                true
            }
            None => false,
        }
    }

    pub fn forward(&mut self) -> bool {
        match self.forward.pop() {
            Some(r) => {
                let cur = std::mem::replace(&mut self.current, r);
                self.back.push(cur);
                true
            }
            None => false,
        }
    }
}

pub struct HermesApp {
    pub focus: FocusHandle,
    pub history: History,
    pub overlay: Overlay,

    pub groups: Vec<Group>,
    pub instances: Vec<InstanceVm>,
    pub summary: LibrarySummary,
    pub collapsed: HashSet<String>,
    pub loader_filter: Option<LoaderKind>,
    pub library_filter: Entity<InputState>,
    pub list_view: bool,

    pub mods: Vec<ModVm>,
    pub selected_mods: BTreeSet<usize>,
    pub mod_filter: ModFilter,
    pub content_kind: ContentKind,
    pub mod_filter_input: Entity<InputState>,

    pub running: Option<RunningSession>,
    pub tasks: Vec<TaskVm>,

    pub palette_input: Entity<InputState>,
    pub compact_density: bool,

    placeholders_locale: Option<Locale>,
    /// Linux: left button pressed on the drag region (a move starts on the next mouse move).
    pub titlebar_pressed: bool,
    _subscriptions: Vec<Subscription>,
}

impl HermesApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let library_filter = cx.new(|cx| InputState::new(window, cx));
        let mod_filter_input = cx.new(|cx| InputState::new(window, cx));
        let palette_input = cx.new(|cx| InputState::new(window, cx));
        let mut subs = Vec::new();
        for input in [&library_filter, &mod_filter_input] {
            subs.push(cx.subscribe(input, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }));
        }
        subs.push(cx.subscribe_in(&palette_input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.run_first_palette_item(window, cx),
            _ => {}
        }));
        // Re-render when the theme or the language changes.
        subs.push(cx.observe_global::<crate::theme::ActiveTheme>(|_, cx| cx.notify()));
        subs.push(cx.observe_global::<I18n>(|_, cx| cx.notify()));
        // Grid columns and the maximize/restore icon depend on the window size/state.
        subs.push(cx.observe_window_bounds(window, |_, _, cx| cx.notify()));

        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            focus,
            history: History::new(Route::Library),
            overlay: Overlay::None,
            groups: mock::groups(),
            instances: mock::instances(),
            summary: mock::summary(),
            collapsed: mock::collapsed_groups().into_iter().collect(),
            loader_filter: None,
            library_filter,
            list_view: false,
            mods: mock::mods(),
            selected_mods: [1, 3].into_iter().collect(),
            mod_filter: ModFilter::All,
            content_kind: ContentKind::Mods,
            mod_filter_input,
            running: mock::running(),
            tasks: mock::tasks(),
            palette_input,
            compact_density: false,
            placeholders_locale: None,
            titlebar_pressed: false,
            _subscriptions: subs,
        }
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        self.history.push(route);
        self.overlay = Overlay::None;
        self.selected_mods.clear();
        cx.notify();
    }

    pub fn replace_route(&mut self, route: Route, cx: &mut Context<Self>) {
        self.history.replace(route);
        cx.notify();
    }

    pub fn instance(&self, id: &str) -> Option<&InstanceVm> {
        self.instances.iter().find(|i| i.id == id)
    }

    fn open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = if self.overlay == Overlay::Palette { Overlay::None } else { Overlay::Palette };
        if self.overlay == Overlay::Palette {
            self.palette_input.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn new_instance(&mut self, _: &NewInstance, _: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Overlay::NewInstance;
        cx.notify();
    }

    fn open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Settings(SettingsSection::Appearance), cx);
    }

    pub fn go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        if self.history.back() {
            self.overlay = Overlay::None;
            cx.notify();
        }
    }

    pub fn go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
        if self.history.forward() {
            self.overlay = Overlay::None;
            cx.notify();
        }
    }

    /// Esc: close the overlay, else clear the selection.
    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay != Overlay::None {
            self.overlay = Overlay::None;
            self.focus.focus(window, cx);
        } else {
            self.selected_mods.clear();
        }
        cx.notify();
    }

    pub fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Overlay::None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn sync_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = cx.global::<I18n>().locale();
        if self.placeholders_locale == Some(locale) {
            return;
        }
        self.placeholders_locale = Some(locale);
        let lib = t(cx, "library-filter-placeholder");
        let mods = crate::i18n::ta(cx, "content-filter-placeholder", crate::args![("count", self.mods.len() as i64)]);
        let pal = t(cx, "palette-placeholder");
        self.library_filter.update(cx, |s, cx| s.set_placeholder(lib, window, cx));
        self.mod_filter_input.update(cx, |s, cx| s.set_placeholder(mods, window, cx));
        self.palette_input.update(cx, |s, cx| s.set_placeholder(pal, window, cx));
    }

    fn render_content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.history.current.clone() {
            Route::Library => self.render_library(window, cx),
            Route::Instance { id, tab } => self.render_instance(&id, tab, window, cx),
            Route::Discover => self.render_placeholder_page("nav-discover", cx),
            Route::Skins => self.render_placeholder_page("nav-skins", cx),
            Route::Settings(section) => self.render_settings(section, window, cx),
        }
    }

    fn render_placeholder_page(&self, title_id: &str, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        div()
            .flex()
            .flex_col()
            .px(px(28.))
            .py(px(24.))
            .child(
                div()
                    .text_size(px(24.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c.text)
                    .child(t(cx, title_id)),
            )
            .child(crate::ui::widgets::under_construction(
                t(cx, "under-construction-title"),
                t(cx, "under-construction-body"),
                cx,
            ))
            .into_any_element()
    }
}

impl Focusable for HermesApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for HermesApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_placeholders(window, cx);
        let c = colors(cx);
        let font: SharedString = cx.global::<crate::theme::ActiveTheme>().fonts.ui.clone();
        let rail = self.render_rail(cx);
        let topbar = self.render_topbar(window, cx);
        let content = self.render_content(window, cx);
        let batch_bar = self.render_batch_bar(cx);
        let overlay = match self.overlay {
            Overlay::None => None,
            Overlay::Palette => Some(self.render_palette(window, cx)),
            Overlay::Tasks => Some(self.render_tasks(cx)),
            Overlay::NewInstance => Some(self.render_new_instance(cx)),
        };
        div()
            .id("hermes-root")
            .key_context(SHELL_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(Self::new_instance))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::go_forward))
            .on_action(cx.listener(Self::dismiss))
            .relative()
            .size_full()
            .flex()
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(13.))
            .font_family(font)
            .child(rail)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .child(topbar)
                    .child(
                        div()
                            .id("content-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(content),
                    )
                    .when_some(batch_bar, |d, b| d.child(b)),
            )
            .when_some(overlay, |d, o| d.child(o))
    }
}

/// Click handler helper: `on_click(listener(cx, |this, cx| ...))`.
pub fn click<F>(cx: &mut Context<HermesApp>, f: F) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static
where
    F: Fn(&mut HermesApp, &mut Window, &mut Context<HermesApp>) + 'static,
{
    cx.listener(move |this, _: &ClickEvent, window, cx| f(this, window, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_back_forward() {
        let mut h = History::new(Route::Library);
        assert!(!h.can_back());
        h.push(Route::Discover);
        h.push(Route::Skins);
        assert!(h.back());
        assert_eq!(h.current, Route::Discover);
        assert!(h.can_forward());
        assert!(h.forward());
        assert_eq!(h.current, Route::Skins);
        h.back();
        h.push(Route::Library);
        assert!(!h.can_forward(), "a new navigation clears the forward stack");
        h.push(Route::Library);
        assert_eq!(h.back.len(), 2, "pushing the current route is a no-op");
    }

    #[test]
    fn replace_does_not_create_history() {
        let mut h = History::new(Route::Instance { id: "x".into(), tab: InstanceTab::Content });
        h.replace(Route::Instance { id: "x".into(), tab: InstanceTab::Logs });
        assert!(!h.can_back());
    }
}
