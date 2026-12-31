//! Bedrock Edition pieces of the UI (prototype frames 69–72): the Home tab of a Bedrock instance
//! and the cards shared with the new-instance dialog and the instance settings.

use std::rc::Rc;
use std::time::SystemTime;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, Window, div,
    linear_color_stop, linear_gradient, px,
};
use hermes_bedrock::servers::{self, ServerChange};
use hermes_bedrock::{BedrockData, Server, World, link};
use hermes_core::Localize as _;
use hermes_core::instance::BedrockTarget;

use crate::app::{HermesApp, click};
use crate::i18n::{t, ta};
use crate::model::InstanceVm;
use crate::services::AppModels;
use crate::services::bedrock::{Ownership, ownership_of};
use crate::services::instances::GRADIENTS;
use crate::services::launch::LaunchOptions;
use crate::services::toasts::ToastKind;
use crate::theme::{colors, hsla};
use crate::ui::kit::{card, drag_handle, dropdown_menu, dropdown_trigger, field_label, float};
use crate::ui::library::last_played_text;
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::{ButtonKind, button, icon};

fn days_since(when: Option<SystemTime>) -> Option<u32> {
    let secs = when?.elapsed().ok()?.as_secs();
    u32::try_from(secs / 86_400).ok()
}

/// Plays a Bedrock instance on a world or server picked on screen.
fn play_target(instance: &str, target: BedrockTarget, cx: &mut App) {
    let options = LaunchOptions { bedrock_target: Some(target), ..Default::default() };
    AppModels::get(cx).sessions.update(cx, |s, cx| s.play(instance, options, cx));
}

fn join_experience(instance: &str, experience: String, cx: &mut App) {
    let options = LaunchOptions { bedrock_experience: Some(experience), ..Default::default() };
    AppModels::get(cx).sessions.update(cx, |s, cx| s.play(instance, options, cx));
}

/// Short text of the "what Play does" header chip.
pub fn target_chip(target: &BedrockTarget, cx: &App) -> (IconName, SharedString) {
    match target {
        BedrockTarget::Menu => (IconName::House, t(cx, "bedrock-chip-menu")),
        BedrockTarget::World { name, .. } => {
            (IconName::TreePine, ta(cx, "bedrock-chip-world", crate::args![("name", name.clone())]))
        }
        BedrockTarget::Server { name, .. } => {
            (IconName::LogIn, ta(cx, "bedrock-chip-server", crate::args![("name", name.clone())]))
        }
    }
}

/// Entries of the Play menu of a Bedrock instance: main menu, saved servers, recent worlds.
pub fn play_entries(inst: &InstanceVm, disabled: bool, cx: &mut Context<HermesApp>) -> Vec<MenuEntry> {
    let data = AppModels::get(cx).bedrock.read(cx).data.clone();
    let id = inst.id.clone();
    let item = |glyph, label: SharedString, target: BedrockTarget| {
        let id = id.clone();
        MenuEntry::item(glyph, label, move |_, _, cx| play_target(&id, target.clone(), cx)).disabled(disabled)
    };
    let mut entries = vec![item(IconName::House, t(cx, "bedrock-target-menu"), BedrockTarget::Menu)];
    if !data.servers.is_empty() {
        entries.push(MenuEntry::Header(t(cx, "action-join-server")));
        for s in data.servers.iter().take(8) {
            let target = BedrockTarget::Server { name: s.name.clone(), host: s.host.clone(), port: s.port };
            entries.push(item(IconName::LogIn, s.name.clone().into(), target));
        }
    }
    entries.extend(experience_entries(inst, disabled, cx));
    if !data.worlds.is_empty() {
        entries.push(MenuEntry::Header(t(cx, "action-open-world")));
        for w in data.worlds.iter().take(8) {
            let target = BedrockTarget::World { id: w.id.clone(), name: w.name.clone() };
            entries.push(item(IconName::TreePine, w.name.clone().into(), target));
        }
    }
    entries
}

/// "Recent experiences" and one entry per experience, for the Play menus and the context menu;
/// empty when the player has joined none.
pub fn experience_entries(inst: &InstanceVm, disabled: bool, cx: &mut Context<HermesApp>) -> Vec<MenuEntry> {
    let experiences = AppModels::get(cx).bedrock.read(cx).data.experiences.clone();
    if experiences.is_empty() {
        return Vec::new();
    }
    let mut entries = vec![MenuEntry::Header(t(cx, "bedrock-experiences-title"))];
    for e in experiences.into_iter().take(5) {
        let (id, experience) = (inst.id.clone(), e.id);
        let entry =
            MenuEntry::item(IconName::Sparkles, e.name, move |_, _, cx| join_experience(&id, experience.clone(), cx));
        entries.push(entry.disabled(disabled));
    }
    entries
}

/// Whether the Play menu of a Bedrock instance has more than the main menu to offer. Reads the
/// game's data in the background the first time.
pub fn has_play_choices(cx: &mut Context<HermesApp>) -> bool {
    let bedrock = AppModels::get(cx).bedrock;
    if !bedrock.read(cx).loaded {
        bedrock.update(cx, |b, cx| b.ensure_loaded(cx));
    }
    let data = &bedrock.read(cx).data;
    !(data.servers.is_empty() && data.worlds.is_empty() && data.experiences.is_empty())
}

/// Icon tile + title + subtitle, with an optional action on the right.
pub fn status_card(
    glyph: IconName,
    tone: gpui_kit::Hsla,
    tone_soft: gpui_kit::Hsla,
    title: SharedString,
    subtitle: SharedString,
    action: Option<AnyElement>,
    cx: &App,
) -> gpui_kit::Div {
    let c = colors(cx);
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(10.))
        .bg(c.bg)
        .border_1()
        .border_color(c.border)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(36.))
                .rounded(px(8.))
                .bg(tone_soft)
                .child(icon(glyph, 18., tone)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_size(px(12.)).text_color(c.muted).child(subtitle)),
        )
        .when_some(action, |d, a| d.child(a))
}

fn xbox_button(id: &'static str, cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    button(id, ButtonKind::Secondary, Some(IconName::ExternalLink), t(cx, "bedrock-open-xbox"), false, cx)
        .on_click(|_, _, cx| cx.open_url(link::XBOX_APP))
}

/// "Which Hermes accounts own it", with a neutral text when nothing is known.
pub fn license_card(cx: &App) -> gpui_kit::Div {
    let c = colors(cx);
    let accounts = AppModels::get(cx).accounts.read(cx);
    let ownership = if crate::services::Services::get(cx).mock {
        Ownership::Owned(vec!["Alex_Builder".into()])
    } else {
        ownership_of(&accounts.accounts)
    };
    match ownership {
        Ownership::Owned(names) => status_card(
            IconName::BadgeCheck,
            c.success,
            c.success_soft,
            ta(cx, "bedrock-license-owned", crate::args![("names", names.join(", "))]),
            t(cx, "bedrock-license-owned-desc"),
            None,
            cx,
        ),
        Ownership::NotFound => status_card(
            IconName::CircleAlert,
            c.warning,
            c.warning_soft,
            t(cx, "bedrock-license-none"),
            t(cx, "bedrock-license-none-desc"),
            None,
            cx,
        ),
        Ownership::Unknown => status_card(
            IconName::CircleQuestionMark,
            c.muted,
            c.surface2,
            t(cx, "bedrock-license-unknown"),
            t(cx, "bedrock-license-unknown-desc"),
            None,
            cx,
        ),
    }
}

/// The game always signs in with the Xbox app's account.
pub fn account_card(cx: &App) -> gpui_kit::Div {
    let c = colors(cx);
    status_card(
        IconName::CircleUser,
        c.accent,
        c.accent_soft,
        t(cx, "bedrock-account-title"),
        t(cx, "bedrock-account-desc"),
        Some(xbox_button("bedrock-xbox-card", cx).into_any_element()),
        cx,
    )
}

/// The three "what Play does" choices, shared by the dialog and the settings. `open` is whether
/// the world/server list is showing.
pub fn target_picker<V: 'static>(
    current: &BedrockTarget,
    data: &BedrockData,
    open: bool,
    cx: &mut Context<V>,
    on_pick: impl Fn(&mut V, BedrockTarget, &mut Context<V>) + 'static,
    on_toggle: impl Fn(&mut V, bool, &mut Context<V>) + 'static,
) -> AnyElement {
    let c = colors(cx);
    let on_pick = Rc::new(on_pick);
    let on_toggle = Rc::new(on_toggle);
    let worlds: Vec<(SharedString, BedrockTarget)> = data
        .worlds
        .iter()
        .take(20)
        .map(|w| (w.name.clone().into(), BedrockTarget::World { id: w.id.clone(), name: w.name.clone() }))
        .collect();
    let servers: Vec<(SharedString, BedrockTarget)> = data
        .servers
        .iter()
        .take(20)
        .map(|s| {
            let target = BedrockTarget::Server { name: s.name.clone(), host: s.host.clone(), port: s.port };
            (s.name.clone().into(), target)
        })
        .collect();
    let rows = [
        (0usize, "bedrock-target-menu", "bedrock-target-menu-desc", Vec::new()),
        (1, "bedrock-target-world", "bedrock-target-world-desc", worlds),
        (2, "bedrock-target-server", "bedrock-target-server-desc", servers),
    ];
    let selected = match current {
        BedrockTarget::Menu => 0,
        BedrockTarget::World { .. } => 1,
        BedrockTarget::Server { .. } => 2,
    };
    let selected_label: SharedString = match current {
        BedrockTarget::Menu => SharedString::default(),
        BedrockTarget::World { name, .. } | BedrockTarget::Server { name, .. } => name.clone().into(),
    };
    let mut list = div().flex().flex_col().gap(px(4.));
    for (i, title, desc, choices) in rows {
        let active = i == selected;
        let enabled = i == 0 || active || !choices.is_empty();
        let first = choices.first().map(|c| c.1.clone()).or_else(|| (i == 0).then_some(BedrockTarget::Menu));
        let pick = on_pick.clone();
        let row = div()
            .id(("bedrock-target", i))
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(px(46.))
            .px(px(12.))
            .py(px(6.))
            .rounded(px(8.))
            .when(active, |d| d.bg(c.accent_soft))
            .when(enabled, |d| d.cursor_pointer())
            .when(!enabled, |d| d.opacity(0.5))
            .child(crate::ui::settings_view::radio(active, &c))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(t(cx, title)))
                    .child(div().text_size(px(11.)).text_color(c.muted).child(t(cx, desc))),
            )
            .when(enabled && !active, |d| {
                d.on_click(cx.listener(move |v, _, _, cx| {
                    if let Some(target) = first.clone() {
                        pick(v, target, cx);
                    }
                }))
            });
        let row = if active && i != 0 && !choices.is_empty() {
            let toggle = on_toggle.clone();
            let trigger = dropdown_trigger("bedrock-target-choice", None, selected_label.clone(), open, cx, {
                move |v, _, cx| toggle(v, !open, cx)
            })
            .w(px(220.));
            let items = choices.iter().map(|(n, t)| (n.clone(), t == current)).collect();
            let pick = on_pick.clone();
            let toggle = on_toggle.clone();
            row.child(div().relative().child(trigger).when(open, |d| {
                d.child(float(
                    dropdown_menu("bedrock-target-items", items, cx, move |v, k, _, cx| {
                        if let Some((_, target)) = choices.get(k) {
                            pick(v, target.clone(), cx);
                        }
                        toggle(v, false, cx);
                    })
                    .top(px(38.)),
                ))
            }))
        } else {
            row
        };
        list = list.child(row);
    }
    list.into_any_element()
}

fn world_card(i: usize, world: &World, instance: &str, disabled: bool, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (from, to) = GRADIENTS[(i * 3 + 7) % GRADIENTS.len()];
    let art = match &world.icon {
        Some(path) => div()
            .h(px(104.))
            .w_full()
            .child(gpui_kit::img(path.clone()).size_full().rounded_t(px(11.)).object_fit(gpui_kit::ObjectFit::Cover)),
        None => div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(104.))
            .w_full()
            .rounded_t(px(11.))
            .bg(linear_gradient(
                135.,
                linear_color_stop(hsla(hermes_theme::Rgba::hex(from)), 0.),
                linear_color_stop(hsla(hermes_theme::Rgba::hex(to)), 1.),
            ))
            .child(icon(IconName::Mountain, 34., gpui_kit::white().opacity(0.55))),
    };
    let target = BedrockTarget::World { id: world.id.clone(), name: world.name.clone() };
    let id = instance.to_owned();
    card(&c)
        .overflow_hidden()
        .child(art)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(world.name.clone()))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(c.muted)
                                .child(last_played_text(days_since(world.last_played), cx)),
                        ),
                )
                .child(play_square(("bedrock-world-play", i), disabled, cx, move |cx| {
                    play_target(&id, target.clone(), cx)
                })),
        )
        .into_any_element()
}

fn play_square(
    id: (&'static str, usize),
    disabled: bool,
    cx: &mut Context<HermesApp>,
    on_play: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let c = colors(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(32.))
        .rounded(px(8.))
        .bg(c.accent)
        .child(icon(IconName::Play, 15., c.accent_fg))
        .map(|d| {
            if disabled {
                d.opacity(0.4)
            } else {
                d.cursor_pointer().hover(move |s| s.bg(c.accent_hover)).on_click(move |_, _, cx| on_play(cx))
            }
        })
        .into_any_element()
}

/// What is open in the server column: the "add" form and the row asking to confirm a removal.
#[derive(Default)]
struct ServerForm {
    fields: Option<ServerFields>,
    /// The server the form changes (`None` = it adds one). Kept by value, not position: the list
    /// may be reordered while the form is open.
    editing: Option<Server>,
    removing: Option<usize>,
}

#[derive(Clone)]
struct ServerFields {
    name: Entity<InputState>,
    address: Entity<InputState>,
    port: Entity<InputState>,
}

impl ServerForm {
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.removing = None;
        // "Add server" while editing turns the form into an empty one.
        if self.fields.is_some() && self.editing.is_none() {
            self.fields = None;
        } else {
            self.open(None, window, cx);
        }
        cx.notify();
    }

    fn open(&mut self, server: Option<Server>, window: &mut Window, cx: &mut Context<Self>) {
        let (name, address, port) = match &server {
            Some(s) => (s.name.clone(), s.host.clone(), s.port.to_string()),
            None => (String::new(), String::new(), "19132".to_owned()),
        };
        let mut input = |value: String| cx.new(|cx| InputState::new(window, cx).default_value(value));
        self.fields = Some(ServerFields { name: input(name), address: input(address), port: input(port) });
        self.editing = server;
        self.removing = None;
        cx.notify();
    }

    /// Saves what was typed; the form stays open when a field is wrong.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.fields else { return };
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        match servers::new_server(&value(&f.name), &value(&f.address), &value(&f.port)) {
            Ok(server) => {
                self.fields = None;
                let edited = self.editing.take();
                AppModels::get(cx).bedrock.update(cx, |b, cx| {
                    let change = match edited {
                        None => Some(ServerChange::Add(server)),
                        Some(old) => {
                            b.data.servers.iter().position(|s| *s == old).map(|at| ServerChange::Replace { at, server })
                        }
                    };
                    match change {
                        Some(change) => b.edit_servers(change, cx),
                        // Removed or changed in the game meanwhile.
                        None => {
                            let message = hermes_bedrock::BedrockError::ServerListChanged.message();
                            AppModels::get(cx).toasts.update(cx, |t, cx| {
                                t.push(ToastKind::Warning, message, None, cx);
                            });
                        }
                    }
                });
            }
            Err(e) => {
                let message = e.message();
                AppModels::get(cx).toasts.update(cx, |t, cx| {
                    t.push(ToastKind::Warning, message, None, cx);
                });
            }
        }
        cx.notify();
    }
}

fn server_form(form: &Entity<ServerForm>, fields: &ServerFields, cx: &mut Context<HermesApp>) -> gpui_kit::Div {
    let c = colors(cx);
    let labeled = |label: SharedString, input: &Entity<InputState>| {
        div().flex().flex_col().gap(px(4.)).child(field_label(label, &c)).child(Input::new(input))
    };
    let label = if form.read(cx).editing.is_some() { "action-save" } else { "bedrock-server-save" };
    let save = button("bedrock-server-save", ButtonKind::Primary, Some(IconName::Check), t(cx, label), false, cx)
        .on_click({
            let form = form.clone();
            move |_, _, cx| form.update(cx, |f, cx| f.save(cx))
        });
    card(&c)
        .gap(px(8.))
        .p(px(12.))
        .child(labeled(t(cx, "bedrock-server-name"), &fields.name))
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(labeled(t(cx, "bedrock-server-address"), &fields.address)))
                .child(div().w(px(90.)).flex_none().child(labeled(t(cx, "bedrock-server-port"), &fields.port))),
        )
        .child(div().flex().justify_end().child(save))
}

/// Pencil icon: opens the form with this server.
fn edit_button(form: &Entity<ServerForm>, i: usize, server: Server, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let form = form.clone();
    div()
        .id(("bedrock-server-edit", i))
        .flex_none()
        .cursor_pointer()
        .p(px(6.))
        .rounded(px(6.))
        .hover(move |s| s.bg(c.surface2))
        .child(icon(IconName::Pencil, 15., c.muted))
        .on_click(move |_, window, cx| form.update(cx, |f, cx| f.open(Some(server.clone()), window, cx)))
        .into_any_element()
}

/// Trash icon; a second click on the "Remove" it turns into deletes the server.
fn remove_button(form: &Entity<ServerForm>, i: usize, confirming: bool, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let form = form.clone();
    let base = div().id(("bedrock-server-remove", i)).flex_none().cursor_pointer().p(px(6.)).rounded(px(6.));
    let base = if confirming {
        base.bg(c.danger).text_color(gpui_kit::white()).text_size(px(12.)).child(t(cx, "bedrock-server-remove"))
    } else {
        base.hover(move |s| s.bg(c.surface2)).child(icon(IconName::Trash, 15., c.muted))
    };
    base.on_click(move |_, _, cx| {
        form.update(cx, |f, cx| {
            if f.removing == Some(i) {
                f.removing = None;
                let change = ServerChange::Remove { at: i };
                AppModels::get(cx).bedrock.update(cx, |b, cx| b.edit_servers(change, cx));
            } else {
                f.removing = Some(i);
            }
            cx.notify();
        })
    })
    .into_any_element()
}

#[derive(Clone)]
struct DraggedServer {
    index: usize,
    name: SharedString,
}

struct ServerPreview(SharedString);

impl Render for ServerPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        div()
            .px(px(12.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(c.surface2)
            .border_1()
            .border_color(c.accent)
            .child(self.0.clone())
    }
}

/// Picks a `.mcworld` and hands it to the game, which does the import itself.
fn import_world(cx: &mut Context<HermesApp>) {
    let chosen =
        cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
    cx.spawn(async move |_, cx| {
        let Ok(Ok(Some(paths))) = chosen.await else { return };
        cx.update(|cx| match paths.iter().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("mcworld"))) {
            Some(path) => cx.open_with_system(path),
            None => {
                let message = hermes_core::Message::new("bedrock-import-not-mcworld");
                AppModels::get(cx).toasts.update(cx, |t, cx| t.info(message, cx));
            }
        });
    })
    .detach();
}

fn column_title(title: SharedString, action: Option<AnyElement>) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .h(px(30.))
        .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(title))
        .when_some(action, |d, a| d.child(a))
}

impl HermesApp {
    /// Home tab of a Bedrock instance: jump into a world or a server.
    pub fn render_bedrock_home(
        &mut self,
        inst: &InstanceVm,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let models = AppModels::get(cx);
        if !models.bedrock.read(cx).loaded {
            models.bedrock.update(cx, |b, cx| b.ensure_loaded(cx));
        }
        let (loaded, installed, waiting, data) = {
            let b = models.bedrock.read(cx);
            (b.loaded, b.install.is_some(), b.waiting_for_install(), b.data.clone())
        };
        let disabled =
            !installed || models.sessions.read(cx).is_running(&inst.id) || models.jobs.read(cx).is_locked(&inst.id);
        let install_banner = (loaded && !installed).then(|| {
            let open = button(
                "bedrock-home-store",
                ButtonKind::Primary,
                Some(IconName::Store),
                t(cx, "bedrock-open-store"),
                false,
                cx,
            )
            .on_click(|_, _, cx| {
                cx.open_url(&link::store_page());
                AppModels::get(cx).bedrock.update(cx, |b, cx| b.watch_install(cx));
            });
            let subtitle = t(cx, if waiting { "bedrock-waiting-install" } else { "bedrock-not-installed-desc" });
            status_card(
                IconName::PackageX,
                c.warning,
                c.warning_soft,
                t(cx, "bedrock-not-installed"),
                subtitle,
                Some(open.into_any_element()),
                cx,
            )
        });

        let import = button(
            "bedrock-import-world",
            ButtonKind::Ghost,
            Some(IconName::FileUp),
            t(cx, "bedrock-import-world"),
            true,
            cx,
        )
        .on_click(click(cx, |_, _, cx| import_world(cx)));
        let mut worlds = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(10.))
            .child(column_title(t(cx, "bedrock-worlds-title"), installed.then(|| import.into_any_element())));
        if loaded && data.worlds.is_empty() {
            worlds = worlds.child(div().text_color(c.muted).child(t(cx, "bedrock-worlds-empty")));
        } else {
            let cards: Vec<AnyElement> = data
                .worlds
                .iter()
                .take(24)
                .enumerate()
                .map(|(i, w)| world_card(i, w, &inst.id, disabled, cx))
                .collect();
            worlds = worlds.child(div().grid().grid_cols(2).gap(px(12.)).children(cards));
        }

        if !data.experiences.is_empty() {
            let rows: Vec<AnyElement> = data
                .experiences
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    let (id, experience) = (inst.id.clone(), e.id.clone());
                    card(&c)
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .p(px(10.))
                        .child(icon(IconName::Sparkles, 18., c.accent))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(e.name.clone()))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c.muted)
                                        .child(last_played_text(days_since(e.last_joined), cx)),
                                ),
                        )
                        .child(play_square(("bedrock-experience-play", i), disabled, cx, move |cx| {
                            join_experience(&id, experience.clone(), cx)
                        }))
                        .into_any_element()
                })
                .collect();
            worlds = worlds
                .child(column_title(t(cx, "bedrock-experiences-title"), None))
                .child(div().grid().grid_cols(2).gap(px(12.)).children(rows))
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "bedrock-experiences-note")));
        }

        let form = self.screen::<ServerForm>(cx, |cx| {
            let form = cx.new(|_| ServerForm::default());
            cx.observe(&form, |_, _, cx| cx.notify()).detach();
            form
        });
        let add = button(
            "bedrock-add-server",
            ButtonKind::Ghost,
            Some(IconName::Plus),
            t(cx, "bedrock-add-server"),
            true,
            cx,
        )
        .on_click({
            let form = form.clone();
            click(cx, move |_, window, cx| form.update(cx, |f, cx| f.toggle(window, cx)))
        });
        // Without the game's data folder there is no list to write to.
        let editable = installed && (data.root.is_some() || crate::services::Services::get(cx).mock);
        let mut servers = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(380.))
            .gap(px(10.))
            .child(column_title(t(cx, "bedrock-servers-title"), editable.then(|| add.into_any_element())));
        if let Some(fields) = form.read(cx).fields.clone() {
            servers = servers.child(server_form(&form, &fields, cx));
        }
        if loaded && data.servers.is_empty() {
            servers = servers.child(div().text_color(c.muted).child(t(cx, "bedrock-servers-empty")));
        }
        let confirming = form.read(cx).removing;
        for (i, s) in data.servers.iter().enumerate() {
            let target = BedrockTarget::Server { name: s.name.clone(), host: s.host.clone(), port: s.port };
            let id = inst.id.clone();
            let name: SharedString = s.name.clone().into();
            let remove = remove_button(&form, i, confirming == Some(i), cx);
            let edit = edit_button(&form, i, s.clone(), cx);
            servers = servers.child(
                card(&c)
                    .id(("bedrock-server", i))
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .p(px(10.))
                    .drag_over::<DraggedServer>(move |st, _, _, _| st.border_color(c.accent))
                    .on_drop({
                        let form = form.clone();
                        move |d: &DraggedServer, _, cx| {
                            // A pending "Remove" points at a position: the positions are about to change.
                            form.update(cx, |f, cx| {
                                f.removing = None;
                                cx.notify();
                            });
                            let change = ServerChange::Move { from: d.index, to: i };
                            if d.index != i {
                                AppModels::get(cx).bedrock.update(cx, |b, cx| b.edit_servers(change, cx));
                            }
                        }
                    })
                    .child(drag_handle(("bedrock-server-grip", i), editable, &c).when(editable, |d| {
                        d.on_drag(DraggedServer { index: i, name }, |d, _, _, cx| {
                            cx.new(|_| ServerPreview(d.name.clone()))
                        })
                    }))
                    .child(icon(IconName::Server, 18., c.muted))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(s.name.clone()))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(c.muted)
                                    .child(format!("{}:{}", s.host, s.port)),
                            ),
                    )
                    .when(editable, |d| d.child(edit).child(remove))
                    .child(play_square(("bedrock-server-play", i), disabled, cx, move |cx| {
                        play_target(&id, target.clone(), cx)
                    })),
            );
        }
        let account = card(&c)
            .gap(px(8.))
            .p(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon(IconName::CircleUser, 18., c.accent))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "bedrock-account-title"))),
            )
            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "bedrock-account-switch")))
            .child(xbox_button("bedrock-xbox-home", cx).justify_center());
        servers = servers
            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "bedrock-shared-note")))
            .child(account);

        // Header and tabs stay put; only this body scrolls.
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(16.))
            .px(px(28.))
            .py(px(18.))
            .when_some(install_banner, |d, b| d.child(b))
            .child(div().flex().flex_none().items_start().gap(px(24.)).child(worlds).child(servers))
            .overflow_y_scrollbar()
            .id("bedrock-home-scroll")
            .into_any_element()
    }
}
