//! Root view: shell (rail + top bar), router with history, overlays and keyboard shortcuts.
//!
//! ## Adding a screen (extension point)
//!
//! Every [`Route`] dispatches to a free function `crate::ui::<module>::render(app, window, cx)`
//! returning an `AnyElement`. Screens read the app state from [`crate::services::AppModels`] and the
//! domain services from [`crate::services::Services`]; the root view already re-renders whenever a
//! model notifies. Screen-local state (inputs, selections, search results) lives in an entity owned
//! by the screen module, obtained with [`HermesApp::screen`]:
//!
//! ```ignore
//! pub struct DiscoverState { query: Entity<InputState>, ... }
//! pub fn render(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
//!     let state = app.screen::<DiscoverState>(cx, |cx| cx.new(|cx| DiscoverState::new(window, cx)));
//!     ...
//! }
//! ```
//!
//! Modal routes ([`Route::is_modal`]: new instance, icon picker) are drawn over the previous page;
//! their module renders the whole modal (scrim included) and closes it with
//! [`HermesApp::close_modal`].

use std::any::{Any, TypeId};
use std::collections::{BTreeSet, HashMap};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use hermes_core::Locale;

use crate::i18n::{I18n, t};
use crate::services::AppModels;
use crate::theme::colors;

gpui_kit::actions!(hermes, [OpenPalette, NewInstance, OpenSettings, GoBack, GoForward, FocusFilter, Dismiss, Refresh]);

/// Context name of the shell's key bindings.
pub const SHELL_CONTEXT: &str = "HermesShell";

/// Binds the launcher shortcuts (the user's map from `config.toml`; see
/// [`crate::services::shortcuts`], which also rebinds them when they are edited).
pub fn bind_keys(cx: &mut App) {
    crate::services::shortcuts::init(cx);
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

/// Pages of the global Settings screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPage {
    Appearance,
    /// Window and process behaviour (close to the system tray).
    Behavior,
    Java,
    Sandbox,
    Downloads,
    Shortcuts,
    /// Opt-in features (Server Hub).
    Experimental,
    Advanced,
    About,
}

/// Former name, kept for existing code.
pub type SettingsSection = SettingsPage;

impl SettingsPage {
    pub const ALL: [SettingsPage; 9] = [
        SettingsPage::Appearance,
        SettingsPage::Behavior,
        SettingsPage::Java,
        SettingsPage::Sandbox,
        SettingsPage::Downloads,
        SettingsPage::Shortcuts,
        SettingsPage::Experimental,
        SettingsPage::Advanced,
        SettingsPage::About,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Library,
    Instance {
        id: String,
        tab: InstanceTab,
    },
    Discover,
    /// New-instance wizard (modal).
    NewInstance,
    /// Icon picker for an instance (modal).
    IconPicker {
        instance: String,
    },
    /// Accounts and skins.
    Accounts,
    Settings(SettingsPage),
    /// Server Hub (opt-in feature; see `ui::server_hub`).
    ServerHub(crate::ui::server_hub::HubRoute),
    /// Share world (opt-in feature; see `ui::share_world`).
    ShareWorld,
}

impl Route {
    /// Modal routes are drawn over the previous page.
    pub fn is_modal(&self) -> bool {
        matches!(self, Route::NewInstance | Route::IconPicker { .. })
    }

    /// Pages that fill the content area and scroll their own regions (side navigation fixed, only
    /// the page body scrolls). Every other page scrolls as a whole inside the shell.
    pub fn fills_viewport(&self) -> bool {
        match self {
            Route::Settings(_) | Route::Discover | Route::Accounts => true,
            Route::Instance { tab, .. } => matches!(tab, InstanceTab::Logs | InstanceTab::Settings),
            Route::ServerHub(_) | Route::ShareWorld => true,
            Route::Library | Route::NewInstance | Route::IconPicker { .. } => false,
        }
    }

    /// Key of the shell's scroll position: each kind of page keeps its own offset.
    fn scroll_key(&self) -> &'static str {
        match self {
            Route::Library | Route::NewInstance | Route::IconPicker { .. } => "content-scroll-library",
            Route::Instance { .. } => "content-scroll-instance",
            Route::Discover => "content-scroll-discover",
            Route::Accounts => "content-scroll-accounts",
            Route::Settings(_) => "content-scroll-settings",
            Route::ServerHub(_) => "content-scroll-hub",
            Route::ShareWorld => "content-scroll-share",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    None,
    Palette,
    Tasks,
    /// "Play offline" / "Create offline profile" dialog (`ui::account_switcher`).
    OfflinePlay,
    /// "Delete group" confirmation (`ui::library::groups`).
    DeleteGroup,
    /// "Reinstall modpack" confirmation (`ui::pack_reinstall`).
    Reinstall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentKind {
    Mods,
    ResourcePacks,
    Shaders,
    /// Legacy jar mods merged into `minecraft.jar` (versions ≤ 1.5.2, alpha/beta).
    JarMods,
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

    /// The page under the current route: itself, or the last non-modal route when a modal is open.
    pub fn page(&self) -> Route {
        if !self.current.is_modal() {
            return self.current.clone();
        }
        self.back.iter().rev().find(|r| !r.is_modal()).cloned().unwrap_or(Route::Library)
    }
}

pub struct HermesApp {
    pub focus: FocusHandle,
    pub history: History,
    pub overlay: Overlay,

    // Library UI state.
    pub loader_filter: Option<crate::ui::library::arrange::Flavor>,
    pub library_filter: Entity<InputState>,
    pub list_view: bool,

    // Content tab UI state (per open instance; reset on navigation).
    pub selected_mods: BTreeSet<usize>,
    pub mod_filter: ModFilter,
    pub content_kind: ContentKind,
    pub mod_filter_input: Entity<InputState>,

    pub palette_input: Entity<InputState>,
    pub compact_density: bool,

    /// Instance whose "Browse content" opened Discover (Discover locks version/loader to it).
    pub discover_for: Option<String>,
    /// Open context menu (see `ui::menu`).
    pub menu: Option<crate::ui::menu::MenuState>,
    /// The language list of Settings → Appearance is open.
    pub language_menu: bool,
    /// Instance waiting for the "Reinstall" confirmation.
    pub pending_reinstall: Option<String>,
    /// Instance settings sub-page (Settings tab).
    pub instance_settings_page: crate::ui::instance_settings::SettingsSubPage,
    /// Group waiting for the "Delete group" confirmation.
    pub pending_group_delete: Option<crate::ui::library::groups::PendingDelete>,

    /// Screen-local state entities, keyed by type (see [`HermesApp::screen`]).
    screens: HashMap<TypeId, Box<dyn Any>>,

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
        // Every app model re-renders the shell.
        let m = AppModels::get(cx);
        subs.push(cx.observe(&m.instances, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&m.jobs, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&m.accounts, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&m.sessions, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&m.settings, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&m.toasts, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&m.missing, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&m.bedrock, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&m.content, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&crate::services::data_location::DataLocationModel::get(cx), |_, _, cx| cx.notify()));
        // Lets models and toast actions navigate (e.g. "Show" missing files).
        let shell = cx.entity().downgrade();
        cx.set_global(crate::services::missing_files::ShellHandle(shell));

        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let (start, settings_page) = start_route();
        // `HERMES_START_MOCK_INSTALL=<title>` (mock mode) "installs" a mod into the start instance
        // a moment after startup — a data pack into its first world when the start tab is Worlds —
        // so the list updates live and the install toast shows (screenshots of the refresh).
        if let (Route::Instance { id, tab }, Some(title), true) = (
            &start,
            std::env::var("HERMES_START_MOCK_INSTALL").ok().filter(|t| !t.is_empty()),
            crate::services::Services::get(cx).mock,
        ) {
            let id = id.clone();
            let worlds_tab = *tab == InstanceTab::Worlds;
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                cx.update(|cx| {
                    let name = crate::services::AppModels::get(cx)
                        .instances
                        .read(cx)
                        .get(&id)
                        .map(|i| i.name.clone())
                        .unwrap_or_default();
                    if worlds_tab {
                        let world = crate::ui::discover_view::WorldTarget {
                            folder: "Mega Base".into(),
                            name: "Mega Base".into(),
                        };
                        crate::ui::discover_view::mock_install_datapack(&id, &world, &title, cx);
                        return;
                    }
                    crate::ui::discover_view::mock_install(
                        &id,
                        &name,
                        &title,
                        "",
                        hermes_platforms::ProjectType::Mod,
                        cx,
                    );
                });
            })
            .detach();
        }
        // `HERMES_START_PLAY=online|offline` presses Play on the start instance once it is loaded
        // (end-to-end checks of the launch flow).
        if let (Route::Instance { id, .. }, Some(mode)) = (&start, std::env::var("HERMES_START_PLAY").ok()) {
            let id = id.clone();
            let instances = m.instances.clone();
            let sessions = m.sessions.clone();
            cx.spawn(async move |_, cx| {
                for _ in 0..100 {
                    if instances.read_with(cx, |l, _| l.loaded) {
                        break;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                }
                let opts = crate::services::launch::LaunchOptions { offline: mode == "offline", ..Default::default() };
                sessions.update(cx, |s, cx| s.play(&id, opts, cx));
            })
            .detach();
        }
        Self {
            focus,
            history: History::new(start),
            // `HERMES_START_TASKS=1` opens the tasks popover (screenshots).
            overlay: if std::env::var_os("HERMES_START_TASKS").is_some() { Overlay::Tasks } else { Overlay::None },
            loader_filter: None,
            library_filter,
            list_view: false,
            selected_mods: BTreeSet::new(),
            mod_filter: ModFilter::All,
            // `HERMES_START_ROUTE=instance/<id>/content/jarmods` opens the Jar mods list (screenshots).
            content_kind: if std::env::var("HERMES_START_ROUTE").is_ok_and(|r| r.ends_with("/content/jarmods")) {
                ContentKind::JarMods
            } else {
                ContentKind::Mods
            },
            mod_filter_input,
            palette_input,
            compact_density: false,
            discover_for: None,
            menu: None,
            language_menu: false,
            pending_reinstall: None,
            instance_settings_page: settings_page,
            pending_group_delete: None,
            screens: HashMap::new(),
            placeholders_locale: None,
            titlebar_pressed: false,
            _subscriptions: subs,
        }
    }

    /// Screen-local state of type `T`, created on first use with `init` and kept for the app's life.
    /// The root view re-renders when the entity notifies.
    pub fn screen<T: 'static>(
        &mut self,
        cx: &mut Context<Self>,
        init: impl FnOnce(&mut Context<Self>) -> Entity<T>,
    ) -> Entity<T> {
        if let Some(e) = self.screens.get(&TypeId::of::<T>()).and_then(|b| b.downcast_ref::<Entity<T>>()) {
            return e.clone();
        }
        let entity = init(cx);
        self._subscriptions.push(cx.observe(&entity, |_, _, cx| cx.notify()));
        self.screens.insert(TypeId::of::<T>(), Box::new(entity.clone()));
        entity
    }

    /// Screen-local state of type `T` if it was already created.
    pub fn screen_existing<T: 'static>(&self, _cx: &App) -> Option<Entity<T>> {
        self.screens.get(&TypeId::of::<T>()).and_then(|b| b.downcast_ref::<Entity<T>>()).cloned()
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        crate::services::shortcuts::cancel_capture(cx);
        // Unsaved Server Hub editor changes: ask first.
        if crate::ui::server_hub::guard_navigation(self, crate::ui::server_hub::Pending::Navigate(route.clone()), cx) {
            return;
        }
        self.history.push(route);
        self.overlay = Overlay::None;
        self.menu = None;
        self.selected_mods.clear();
        cx.notify();
    }

    pub fn replace_route(&mut self, route: Route, cx: &mut Context<Self>) {
        self.history.replace(route);
        cx.notify();
    }

    /// Closes a modal route (back to the page under it).
    pub fn close_modal(&mut self, cx: &mut Context<Self>) {
        if self.history.current.is_modal() {
            if !self.history.back() {
                self.history.replace(Route::Library);
            }
            cx.notify();
        }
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
        self.navigate(Route::NewInstance, cx);
    }

    fn open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Settings(SettingsPage::Appearance), cx);
    }

    pub fn go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        crate::services::shortcuts::cancel_capture(cx);
        if crate::ui::server_hub::guard_navigation(self, crate::ui::server_hub::Pending::Back, cx) {
            return;
        }
        if self.history.back() {
            self.overlay = Overlay::None;
            cx.notify();
        }
    }

    pub fn go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
        crate::services::shortcuts::cancel_capture(cx);
        if crate::ui::server_hub::guard_navigation(self, crate::ui::server_hub::Pending::Forward, cx) {
            return;
        }
        if self.history.forward() {
            self.overlay = Overlay::None;
            cx.notify();
        }
    }

    /// Esc: close the overlay/menu/modal, else clear the selection; when there was nothing to close,
    /// run the action the user bound to Esc alone (Settings → Shortcuts, e.g. Back).
    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if crate::services::shortcuts::is_busy(cx) {
            crate::services::shortcuts::resolve_conflict(false, cx);
            crate::services::shortcuts::cancel_capture(cx);
        } else if self.group_editing(cx).is_some() {
            self.cancel_group_edit(window, cx);
        } else if crate::ui::share_world::dismiss(self, cx) {
            // Closed a Share world confirmation or menu.
        } else if crate::ui::server_hub::dismiss(self, cx) {
            // Closed a Server Hub dialog.
        } else if self.overlay != Overlay::None {
            self.pending_group_delete = None;
            self.overlay = Overlay::None;
            self.focus.focus(window, cx);
        } else if self.menu.is_some() {
            self.menu = None;
        } else if self.history.current.is_modal() {
            self.close_modal(cx);
        } else if !self.selected_mods.is_empty() {
            self.selected_mods.clear();
        } else {
            crate::services::shortcuts::run_plain_escape(window, cx);
        }
        cx.notify();
    }

    /// F5: reload the current screen (Discover runs its search again).
    fn refresh(&mut self, _: &Refresh, _window: &mut Window, cx: &mut Context<Self>) {
        if self.history.current == Route::Discover {
            crate::ui::discover::refresh(self, cx);
        }
    }

    /// Ctrl+F: focus the filter field of the current list (library, instance content).
    fn focus_filter(&mut self, _: &FocusFilter, window: &mut Window, cx: &mut Context<Self>) {
        let input = match self.history.current {
            Route::Library => Some(self.library_filter.clone()),
            Route::Instance { tab: InstanceTab::Content, .. } => self
                .screen_existing::<crate::ui::instance_content::ContentState>(cx)
                .map(|st| st.read(cx).filter.clone()),
            _ => None,
        };
        if let Some(input) = input {
            input.update(cx, |s, cx| s.focus(window, cx));
        }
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
        let pal = t(cx, "palette-placeholder");
        self.library_filter.update(cx, |s, cx| s.set_placeholder(lib, window, cx));
        self.palette_input.update(cx, |s, cx| s.set_placeholder(pal, window, cx));
    }

    fn render_page(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match route {
            Route::Library => self.render_library(window, cx),
            Route::Instance { id, tab } => self.render_instance(&id, tab, window, cx),
            Route::Discover => crate::ui::discover::render(self, window, cx),
            Route::Accounts => crate::ui::accounts::render(self, window, cx),
            Route::Settings(page) => self.render_settings(page, window, cx),
            Route::ServerHub(r) => crate::ui::server_hub::render(self, r, window, cx),
            Route::ShareWorld => crate::ui::share_world::render(self, window, cx),
            // Modal routes never reach here (`History::page` skips them).
            Route::NewInstance | Route::IconPicker { .. } => self.render_library(window, cx),
        }
    }

    fn render_modal(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        match route {
            Route::NewInstance => Some(crate::ui::new_instance::render(self, window, cx)),
            Route::IconPicker { instance } => Some(crate::ui::icon_picker::render(self, &instance, window, cx)),
            _ => None,
        }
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
        let page = self.history.page();
        let content = self.render_page(page.clone(), window, cx);
        let modal = self.render_modal(self.history.current.clone(), window, cx);
        let batch_bar = self.render_batch_bar(cx);
        let toasts = crate::ui::tasks::render_toasts(cx);
        let menu = self.render_menu(window, cx);
        let overlay = match self.overlay {
            Overlay::None => None,
            Overlay::Palette => Some(self.render_palette(window, cx)),
            Overlay::Tasks => Some(self.render_tasks(cx)),
            Overlay::OfflinePlay => Some(self.render_offline_dialog(window, cx)),
            Overlay::DeleteGroup => Some(self.render_delete_group_dialog(cx)),
            Overlay::Reinstall => Some(self.render_reinstall_dialog(cx)),
        };
        let data_dialog = crate::ui::data_location::render_dialog(self, window, cx);
        let pack_dialog = crate::ui::pack_update::render_dialog(self, window, cx);
        let hub_dialog = crate::ui::server_hub::render_dialog(self, window, cx);
        // Drag and drop of jars/zips/mrpacks (design system §5) over the whole content area.
        let area = div()
            .flex_1()
            .min_h_0()
            .drag_over::<gpui_kit::ExternalPaths>(move |s, _, _, _| s.bg(c.accent_soft))
            .on_drop(cx.listener(|this, paths: &gpui_kit::ExternalPaths, _, cx| {
                this.on_files_dropped(paths.paths().to_vec(), cx)
            }));
        // Full-height pages (settings, Discover, Logs...) lay out their own scroll regions so their
        // side navigation stays put; the rest scroll as a whole, with a scrollbar.
        // A Bedrock instance page scrolls below its header, which the route alone cannot tell.
        let bedrock_page = matches!(&page, Route::Instance { id, .. }
            if AppModels::get(cx).instances.read(cx).get(id).is_some_and(|i| i.bedrock.is_some()));
        let content_area = if page.fills_viewport() || bedrock_page {
            area.id("content-fill").flex().flex_col().overflow_hidden().child(content).into_any_element()
        } else {
            area.flex().flex_col().child(content).overflow_y_scrollbar().id(page.scroll_key()).into_any_element()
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
            .on_action(cx.listener(Self::focus_filter))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(crate::ui::server_hub::open_hub))
            .on_action(cx.listener(crate::ui::share_world::open_share_world))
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
                    .child(content_area)
                    .when_some(batch_bar, |d, b| d.child(b))
                    .when_some(toasts, |d, b| d.child(b)),
            )
            .when_some(menu, |d, m| d.child(m))
            .when_some(modal, |d, m| d.child(m))
            .when_some(overlay, |d, o| d.child(o))
            .when_some(hub_dialog, |d, o| d.child(o))
            .when_some(pack_dialog, |d, o| d.child(o))
            // Data location dialog (first-run migration, move progress): above everything else.
            .when_some(data_dialog, |d, o| d.child(o))
    }
}

/// Development/screenshot helper: `HERMES_START_ROUTE` opens a route at startup
/// (`library`, `discover`, `accounts`, `new-instance[/import]`, `settings/<page>`, `instance/<id>/<tab>`,
/// `instance/<id>/settings/<general|game|java|sandbox>`, `instance/<id>/content/jarmods`).
fn start_route() -> (Route, crate::ui::instance_settings::SettingsSubPage) {
    use crate::ui::instance_settings::SettingsSubPage;
    let raw = std::env::var("HERMES_START_ROUTE").unwrap_or_default();
    let parts: Vec<&str> = raw.split('/').filter(|p| !p.is_empty()).collect();
    let tab = |s: &str| match s {
        "worlds" => InstanceTab::Worlds,
        "servers" => InstanceTab::Servers,
        "controls" => InstanceTab::Controls,
        "logs" => InstanceTab::Logs,
        "settings" => InstanceTab::Settings,
        _ => InstanceTab::Content,
    };
    let sub = |s: Option<&&str>| match s.copied() {
        Some("java") => SettingsSubPage::Java,
        Some("game") => SettingsSubPage::Game,
        Some("sandbox") => SettingsSubPage::Sandbox,
        _ => SettingsSubPage::General,
    };
    match parts.as_slice() {
        ["discover"] => (Route::Discover, SettingsSubPage::General),
        ["accounts"] => (Route::Accounts, SettingsSubPage::General),
        ["share"] => (Route::ShareWorld, SettingsSubPage::General),
        // `hub`, `hub/rcon/<id>`, `hub/panel/<id>/<server>[/<tab>]` (Server Hub screenshots).
        ["hub", rest @ ..] => {
            (Route::ServerHub(crate::ui::server_hub::HubRoute::parse(rest)), SettingsSubPage::General)
        }
        // `new-instance/import`: the import preview (mock data) for screenshots.
        ["new-instance", ..] => (Route::NewInstance, SettingsSubPage::General),
        ["settings", page] => {
            let p = SettingsPage::ALL
                .into_iter()
                .find(|p| format!("{p:?}").eq_ignore_ascii_case(page))
                .unwrap_or(SettingsPage::Appearance);
            (Route::Settings(p), SettingsSubPage::General)
        }
        ["instance", id, rest @ ..] => {
            let t = rest.first().map(|s| tab(s)).unwrap_or(InstanceTab::Content);
            (Route::Instance { id: (*id).to_owned(), tab: t }, sub(rest.get(1)))
        }
        _ => (Route::Library, SettingsSubPage::General),
    }
}

/// Click handler helper: `on_click(click(cx, |this, window, cx| ...))`.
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
        h.push(Route::Accounts);
        assert!(h.back());
        assert_eq!(h.current, Route::Discover);
        assert!(h.can_forward());
        assert!(h.forward());
        assert_eq!(h.current, Route::Accounts);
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

    #[test]
    fn modal_routes_render_over_the_previous_page() {
        let mut h = History::new(Route::Library);
        h.push(Route::Instance { id: "x".into(), tab: InstanceTab::Settings });
        h.push(Route::IconPicker { instance: "x".into() });
        assert_eq!(h.page(), Route::Instance { id: "x".into(), tab: InstanceTab::Settings });
        let mut h = History::new(Route::NewInstance);
        assert_eq!(h.page(), Route::Library);
        h.push(Route::Discover);
        assert_eq!(h.page(), Route::Discover);
    }
}
