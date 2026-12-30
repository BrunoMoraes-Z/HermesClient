//! Instance → Settings tab (prototype frames 08/09): General, Java and memory, Sandbox and network.
//! Every change is written to `instance.toml` through
//! [`InstanceList::edit_config`](crate::services::InstanceList::edit_config).

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue, ValueMapping};
use gpui_kit::component::{Sizable as _, Size};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, PathPromptOptions, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, Window, div, point, px,
};
use hermes_core::instance::{GcPreset, JavaMode};
use hermes_core::sandbox::{ExtraMount, MountMode, NetworkPolicy};
use hermes_core::{InstanceConfig, Localize as _, Message, Permission, SandboxPolicy, SandboxProfile};
use hermes_java::{Compatibility, JavaInstall, SelectPrefs};

use crate::app::{HermesApp, Route};
use crate::i18n::{I18n, t, ta};
use crate::model::InstanceVm;
use crate::services::{AppModels, Services, java as java_svc};
use crate::theme::{Palette, colors};
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, button, icon, tag};

/// Sub-pages of the instance Settings tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSubPage {
    #[default]
    General,
    /// Game version and mod loader ([`crate::ui::instance_loader`]).
    Game,
    Java,
    Sandbox,
}

const MEM_MIN_MB: f32 = 512.;

/// Settings tab state (inputs and detected Javas).
pub struct SettingsState {
    /// The world/server list of a Bedrock instance is open.
    bedrock_menu: bool,
    pub instance_id: String,
    pub name: Entity<InputState>,
    pub notes: Entity<TextareaState>,
    pub args: Entity<TextareaState>,
    pub memory: Entity<SliderState>,
    /// Typed memory limits (MB), next to the slider.
    pub min_input: Entity<InputState>,
    pub max_input: Entity<InputState>,
    /// Effective `(min, max)` last shown by the slider and the inputs.
    mem_synced: Option<(u32, u32)>,
    pub env_key: Entity<InputState>,
    pub env_value: Entity<InputState>,
    pub javas: Option<Vec<JavaInstall>>,
    pub detecting: bool,
    /// [`java_svc::installs_epoch`] of the last detection.
    javas_epoch: u64,
    pub system_ram_mb: Option<u64>,
    pub mod_count: Option<u32>,
    /// JVM validation of the extra arguments (`-version` run), per line.
    pub jvm_errors: Vec<(usize, SharedString)>,
    pub off_confirm: bool,
    tasks: Vec<Task<()>>,
    save_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl SettingsState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let notes = cx.new(|cx| TextareaState::new(window, cx));
        let args = cx.new(|cx| TextareaState::new(window, cx));
        let ram = hermes_java::system_ram_mb();
        let max = ram.map(|r| r as f32).unwrap_or(32768.).max(4096.);
        let memory = cx.new(|_| {
            SliderState::new()
                .min(MEM_MIN_MB)
                .max(max)
                .step(256.)
                .mapping(ValueMapping::Logarithmic)
                .default_value(SliderValue::Range(1024., 4096.))
        });
        let min_input = cx.new(|cx| InputState::new(window, cx));
        let max_input = cx.new(|cx| InputState::new(window, cx));
        let env_key = cx.new(|cx| InputState::new(window, cx));
        let env_value = cx.new(|cx| InputState::new(window, cx));
        let mut subs = Vec::new();
        for (input, is_min) in [(&min_input, true), (&max_input, false)] {
            subs.push(cx.subscribe_in(input, window, move |s, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    s.commit_memory(is_min, window, cx);
                }
            }));
        }
        subs.push(cx.subscribe_in(&memory, window, |s, _, ev: &SliderEvent, window, cx| {
            let (SliderEvent::Change(v) | SliderEvent::Release(v)) = ev;
            let (min, max) = (round_mb(v.start()), round_mb(v.end()));
            // The config is saved later (debounced): show the dragged values right away.
            s.show_memory_text(min, max, window, cx);
            s.debounce_save(cx, move |c| {
                // Only when the section overrides the global values (moving a disabled slider never saves).
                if c.java.min_memory_mb.is_some() || c.java.max_memory_mb.is_some() {
                    c.java.min_memory_mb = Some(min);
                    c.java.max_memory_mb = Some(max);
                }
            });
        }));
        subs.push(cx.subscribe(&args, |s, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                let parsed = split_args(&text);
                s.jvm_errors.clear();
                s.debounce_save(cx, move |c| c.java.extra_jvm_args = parsed);
            }
        }));
        subs.push(cx.subscribe(&name, |s, input, ev: &InputEvent, cx| {
            // Enter in the name field saves it (same as the Save button).
            if let InputEvent::PressEnter { .. } = ev {
                let name = input.read(cx).value().trim().to_string();
                let id = s.instance_id.clone();
                let read_only = AppModels::get(cx).instances.read(cx).get(&id).is_none_or(|i| i.read_only);
                if !name.is_empty() && !read_only {
                    AppModels::get(cx).instances.update(cx, |l, cx| l.rename(&id, name, cx));
                }
            }
        }));
        subs.push(cx.subscribe(&notes, |s, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                s.debounce_save(cx, move |c| c.instance.notes = text);
            }
        }));
        Self {
            bedrock_menu: false,
            instance_id: String::new(),
            name,
            notes,
            args,
            memory,
            min_input,
            max_input,
            mem_synced: None,
            env_key,
            env_value,
            javas: None,
            detecting: false,
            javas_epoch: java_svc::installs_epoch(),
            system_ram_mb: ram,
            mod_count: None,
            jvm_errors: Vec::new(),
            off_confirm: false,
            tasks: Vec::new(),
            save_task: None,
            _subs: subs,
        }
    }

    fn ensure(&mut self, inst: &InstanceVm, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = inst.config.as_deref();
        let global = cx.global::<crate::settings::AppSettings>().config.java.clone();
        let memory = cfg
            .map(|c| {
                (
                    c.java.min_memory_mb.unwrap_or(global.min_memory_mb),
                    c.java.max_memory_mb.unwrap_or(global.max_memory_mb),
                )
            })
            .unwrap_or((2048, 8192));
        // The values also change outside the inputs (override switch, recommendation, global
        // settings), so this runs even when the instance is the same.
        if self.instance_id != inst.id {
            self.mem_synced = None;
        }
        if self.mem_synced != Some(memory) {
            self.mem_synced = Some(memory);
            self.show_memory(memory.0, memory.1, window, cx);
        }
        // A Java downloaded from the settings must show up here too.
        if self.javas_epoch != java_svc::installs_epoch() && !self.detecting {
            self.javas_epoch = java_svc::installs_epoch();
            self.detect(false, cx);
        }
        if self.instance_id == inst.id {
            return;
        }
        self.instance_id = inst.id.clone();
        self.jvm_errors.clear();
        self.off_confirm = false;
        let name = inst.name.clone();
        let notes = cfg.map(|c| c.instance.notes.clone()).unwrap_or_default();
        let args = cfg.map(|c| c.java.extra_jvm_args.join("\n")).unwrap_or_default();
        self.name.update(cx, |i, cx| i.set_value(name, window, cx));
        self.notes.update(cx, |i, cx| i.set_value(notes, window, cx));
        self.args.update(cx, |i, cx| i.set_value(args, window, cx));
        // Mods count (recommendation) in the background.
        self.mod_count = None;
        if let Some(game) = inst.game_dir() {
            let task = crate::rt::spawn_blocking(cx, move || {
                hermes_instance::content::list_content(&game, hermes_instance::content::ContentKind::Mod)
                    .map(|l| l.iter().filter(|m| m.enabled).count() as u32)
                    .unwrap_or(0)
            });
            self.tasks.push(cx.spawn(async move |this, cx| {
                if let Ok(n) = task.await {
                    let _ = this.update(cx, |s, cx| {
                        s.mod_count = Some(n);
                        cx.notify();
                    });
                }
            }));
        } else {
            self.mod_count = Some(142);
        }
        if self.javas.is_none() {
            self.detect(false, cx);
        }
    }

    fn show_memory_text(&mut self, min: u32, max: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.min_input.update(cx, |i, cx| i.set_value(min.to_string(), window, cx));
        self.max_input.update(cx, |i, cx| i.set_value(max.to_string(), window, cx));
    }

    fn show_memory(&mut self, min: u32, max: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.memory.update(cx, |m, cx| m.set_value(SliderValue::Range(min as f32, max as f32), window, cx));
        self.show_memory_text(min, max, window, cx);
    }

    /// Saves the value typed in the minimum (`is_min`) or maximum input.
    fn commit_memory(&mut self, is_min: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.mem_synced else { return };
        let input = if is_min { &self.min_input } else { &self.max_input };
        let text = input.read(cx).value().to_string();
        let limit = self.system_ram_mb.map(|r| r as u32).unwrap_or(65536);
        let (min, max) = match parse_memory_mb(&text) {
            Some(typed) => apply_memory(current, is_min, typed, limit),
            None => current,
        };
        let id = self.instance_id.clone();
        let editable = AppModels::get(cx).instances.read(cx).get(&id).is_some_and(|i| {
            !i.read_only
                && i.config.as_ref().is_some_and(|c| c.java.min_memory_mb.is_some() || c.java.max_memory_mb.is_some())
        });
        if !editable || (min, max) == current {
            self.show_memory_text(current.0, current.1, window, cx);
            return;
        }
        self.mem_synced = Some((min, max));
        self.show_memory(min, max, window, cx);
        edit(&id, cx, move |c| {
            c.java.min_memory_mb = Some(min);
            c.java.max_memory_mb = Some(max);
        });
    }

    /// Detects installed Javas (`hermes-java`, cached in `<data>/java/detected.json`).
    fn detect(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.detecting {
            return;
        }
        let services = Services::get(cx);
        if services.mock {
            self.javas = Some(java_svc::mock_installs());
            return;
        }
        let java_dir = services.dirs.java();
        let cache = java_dir.join("detected.json");
        if force {
            let _ = std::fs::remove_file(&cache);
        }
        self.detecting = true;
        let task = crate::rt::spawn(cx, async move {
            let opts = hermes_java::DiscoverOptions::from_env(java_dir);
            hermes_java::detect_installs(&opts, &cache).await
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let found = task.await.unwrap_or_default();
            let _ = this.update(cx, |s, cx| {
                s.javas = Some(found);
                s.detecting = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Saves `f` 400 ms after the last change (sliders and text areas emit on every step).
    fn debounce_save(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut InstanceConfig) + 'static) {
        let id = self.instance_id.clone();
        self.save_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            cx.update(|cx| AppModels::get(cx).instances.update(cx, |l, cx| l.edit_config(&id, f, cx)));
        }));
    }

    /// Runs `java <args> -version` with the selected Java to catch unknown flags.
    fn validate_with_jvm(&mut self, java: std::path::PathBuf, cx: &mut Context<Self>) {
        let args = split_args(&self.args.read(cx).value());
        if args.is_empty() {
            self.jvm_errors.clear();
            cx.notify();
            return;
        }
        let task = crate::rt::spawn(cx, async move { hermes_java::validate_jvm_args(&java, &args).await });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.jvm_errors = match result {
                    Ok(Ok(issues)) => issues
                        .iter()
                        .map(|i| {
                            (
                                i.arg_index.unwrap_or(0) + 1,
                                SharedString::from(cx.global::<I18n>().message(&i.message())),
                            )
                        })
                        .collect(),
                    Ok(Err(e)) => vec![(0, cx.global::<I18n>().message(&e.message()).into())],
                    Err(_) => Vec::new(),
                };
                cx.notify();
            });
        }));
    }
}

fn round_mb(v: f32) -> u32 {
    ((v / 256.).round() * 256.).max(MEM_MIN_MB) as u32
}

/// Memory typed by the user, in MB: `6144`, `6.144`, `6 GB`, `1,5g`.
fn parse_memory_mb(text: &str) -> Option<u32> {
    let t = text.trim().to_ascii_lowercase();
    let t = t.strip_suffix('b').unwrap_or(&t);
    let value = if let Some(gb) = t.strip_suffix('g') {
        gb.trim().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.)? * 1024.
    } else {
        let t = t.strip_suffix('m').unwrap_or(t).trim();
        // Separators only group thousands (`6.144`): `6.5` is a mistake, not 65 MB.
        let groups: Vec<&str> = t.split(['.', ',', ' ']).collect();
        let digits = |g: &&str| !g.is_empty() && g.chars().all(|c| c.is_ascii_digit());
        if !groups.iter().all(digits) || groups.iter().skip(1).any(|g| g.len() != 3) {
            return None;
        }
        groups.concat().parse::<u32>().ok()?.into()
    };
    // `as` saturates, and the caller clamps to the system RAM anyway.
    Some(value.round() as u32)
}

/// New `(min, max)` after typing `typed` in one of the inputs: kept within `512..=limit`, the other
/// value follows so the minimum never exceeds the maximum.
fn apply_memory((min, max): (u32, u32), is_min: bool, typed: u32, limit: u32) -> (u32, u32) {
    let floor = MEM_MIN_MB as u32;
    let v = typed.clamp(floor, limit.max(floor));
    if is_min { (v, max.max(v)) } else { (min.min(v), v) }
}

/// One argument per line or separated by spaces (quotes keep spaces).
pub fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cur = String::new();
        let mut quoted = false;
        for ch in line.chars() {
            match ch {
                '"' => quoted = !quoted,
                c if c.is_whitespace() && !quoted => {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                }
                c => cur.push(c),
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

/// Line (1-based) of each argument in the text area.
fn arg_lines(text: &str) -> Vec<usize> {
    let mut v = Vec::new();
    for (i, line) in text.lines().enumerate() {
        for _ in split_args(line) {
            v.push(i + 1);
        }
    }
    v
}

/// A [`tag`] whose text may take several lines.
fn wrapping_tag(label: impl Into<SharedString>, fg: gpui_kit::Hsla, bg: gpui_kit::Hsla) -> gpui_kit::Div {
    let mut t = tag("", None, fg, bg).h_auto().min_h(px(26.)).py(px(3.));
    t.style().flex_shrink = Some(1.);
    t.child(div().min_w_0().child(label.into()))
}

fn card(c: &Palette) -> gpui_kit::Div {
    div().flex().flex_col().gap(px(12.)).p(px(20.)).rounded(px(12.)).bg(c.surface).border_1().border_color(c.border)
}

fn card_header(title: SharedString, desc: SharedString, right: Option<AnyElement>, c: &Palette) -> gpui_kit::Div {
    div()
        .flex()
        .items_start()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_size(px(12.)).text_color(c.muted).child(desc)),
        )
        .when_some(right, |d, r| d.child(r))
}

/// "Override global" switch.
fn override_switch(
    id: &'static str,
    on: bool,
    disabled: bool,
    cx: &App,
    f: impl Fn(bool, &mut App) + 'static,
) -> AnyElement {
    let c = colors(cx);
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "settings-override-global")))
        .child(toggle_switch(id).checked(on).disabled(disabled).on_click(move |v, _, cx| f(*v, cx)))
        .into_any_element()
}

fn radio_dot(active: bool, c: &Palette) -> gpui_kit::Div {
    crate::ui::settings_view::radio(active, c)
}

fn edit(id: &str, cx: &mut App, f: impl FnOnce(&mut InstanceConfig) + 'static) {
    let id = id.to_owned();
    AppModels::get(cx).instances.update(cx, |l, cx| l.edit_config(&id, f, cx));
}

impl HermesApp {
    pub fn render_instance_settings(
        &mut self,
        inst: &InstanceVm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let st = self.screen::<SettingsState>(cx, |cx| cx.new(|cx| SettingsState::new(window, cx)));
        st.update(cx, |s, cx| s.ensure(inst, window, cx));
        // Bedrock: no version, Java or sandbox to configure.
        let bedrock = inst.bedrock.is_some();
        let page = if bedrock { SettingsSubPage::General } else { self.instance_settings_page };
        let nav_item = |i: usize, p: SettingsSubPage, glyph: IconName, label: SharedString, cx: &mut Context<Self>| {
            let active = p == page;
            div()
                .id(("inst-settings-nav", i))
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .cursor_pointer()
                .when(active, |d| d.bg(c.surface2).font_weight(FontWeight::SEMIBOLD))
                .when(!active, |d| d.text_color(c.muted).hover(move |s| s.bg(c.surface2)))
                .child(icon(glyph, 15., if active { c.accent } else { c.muted }))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.instance_settings_page = p;
                    cx.notify();
                }))
        };
        let nav = vec![
            nav_item(0, SettingsSubPage::General, IconName::SlidersHorizontal, t(cx, "inst-settings-general"), cx),
            nav_item(3, SettingsSubPage::Game, IconName::Layers, t(cx, "inst-settings-game"), cx),
            nav_item(1, SettingsSubPage::Java, IconName::Coffee, t(cx, "inst-settings-java"), cx),
            nav_item(2, SettingsSubPage::Sandbox, IconName::Shield, t(cx, "inst-settings-sandbox"), cx),
        ];
        let nav = if bedrock { nav.into_iter().take(1).collect() } else { nav };
        let body = match page {
            SettingsSubPage::General if bedrock => div()
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(self.render_settings_general(inst, &st, cx))
                .child(self.render_settings_bedrock(inst, &st, cx))
                .into_any_element(),
            SettingsSubPage::General => self.render_settings_general(inst, &st, cx),
            SettingsSubPage::Game => crate::ui::instance_loader::render(self, inst, cx),
            SettingsSubPage::Java => self.render_settings_java(inst, &st, cx),
            SettingsSubPage::Sandbox => self.render_settings_sandbox(inst, &st, cx),
        };
        // The sub-page menu stays put; only the sub-page body scrolls (own scrollbar and offset).
        let page_scroll = SharedString::from(format!("inst-settings-scroll-{page:?}"));
        div()
            .flex()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(228.))
                    .h_full()
                    .gap(px(2.))
                    .pl(px(28.))
                    .py(px(18.))
                    .children(nav)
                    .overflow_y_scrollbar()
                    .id("inst-settings-nav"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl(px(20.))
                    .pr(px(28.))
                    .py(px(18.))
                    .gap(px(14.))
                    .when(inst.read_only, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .px(px(14.))
                                .py(px(10.))
                                .rounded(px(10.))
                                .bg(c.warning_soft)
                                .child(icon(IconName::Lock, 15., c.warning))
                                .child(t(cx, "inst-settings-read-only")),
                        )
                    })
                    .child(body)
                    .overflow_y_scrollbar()
                    .id(page_scroll),
            )
            .into_any_element()
    }

    /// "When Play is clicked" of a Bedrock instance.
    fn render_settings_bedrock(
        &mut self,
        inst: &InstanceVm,
        st: &Entity<SettingsState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let Some(spec) = inst.bedrock.clone() else { return div().into_any_element() };
        let bedrock = AppModels::get(cx).bedrock;
        if !bedrock.read(cx).loaded {
            bedrock.update(cx, |b, cx| b.ensure_loaded(cx));
        }
        let data = bedrock.read(cx).data.clone();
        let open = st.read(cx).bedrock_menu;
        let (id, toggle_state) = (inst.id.clone(), st.clone());
        let picker = crate::ui::bedrock::target_picker(
            &spec.target,
            &data,
            open,
            cx,
            move |_: &mut HermesApp, target, cx| {
                edit(&id, cx, move |cfg| {
                    if let Some(spec) = cfg.bedrock.as_mut() {
                        spec.target = target;
                    }
                });
            },
            move |_, open, cx| {
                toggle_state.update(cx, |s, _| s.bedrock_menu = open);
                cx.notify();
            },
        );
        card(&c)
            .gap(px(12.))
            .p(px(16.))
            .child(card_header(t(cx, "bedrock-on-play"), t(cx, "bedrock-on-play-desc"), None, &c))
            .child(picker)
            .into_any_element()
    }

    fn render_settings_general(
        &mut self,
        inst: &InstanceVm,
        st: &Entity<SettingsState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let (name_in, notes_in) = {
            let s = st.read(cx);
            (s.name.clone(), s.notes.clone())
        };
        let groups = AppModels::get(cx).instances.read(cx).groups.clone();
        let group_label: SharedString = groups
            .iter()
            .find(|g| g.id == inst.group && !g.id.is_empty())
            .map(|g| SharedString::from(g.name.clone()))
            .unwrap_or_else(|| t(cx, "library-ungrouped"));
        let label = |text: SharedString| div().text_size(px(12.)).text_color(c.muted).child(text);
        let iid = inst.id.clone();
        let iid_icon = inst.id.clone();
        let iid_group = inst.id.clone();
        let name_for_save = name_in.clone();
        let created = inst
            .config
            .as_ref()
            .map(|c| {
                let d = c.instance.created;
                format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
            })
            .unwrap_or_else(|| "—".into());
        let dir_text = inst.dir.as_ref().map(|d| d.display().to_string()).unwrap_or_else(|| "—".into());
        let dir = inst.dir.clone();
        let locked = inst.read_only;
        card(&c)
            .child(card_header(t(cx, "inst-settings-general"), t(cx, "inst-settings-general-desc"), None, &c))
            .child(
                div()
                    .flex()
                    .gap(px(18.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.))
                            .child(crate::ui::widgets::art(&inst.art, 72., 14.))
                            .child(
                                div()
                                    .id("settings-change-icon")
                                    .text_size(px(12.))
                                    .text_color(c.accent)
                                    .cursor_pointer()
                                    .child(t(cx, "instance-change-icon"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.navigate(Route::IconPicker { instance: iid_icon.clone() }, cx)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(px(8.))
                            .child(label(t(cx, "inst-settings-name")))
                            .child(
                                // Enter saves (subscription in `SettingsState::new`), Esc restores the name.
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .when(!locked, |d| {
                                        let input = name_in.clone();
                                        let saved = inst.name.clone();
                                        d.on_key_down(move |ev: &gpui_kit::KeyDownEvent, w, cx| {
                                            if ev.keystroke.key == "escape"
                                                && input.read(cx).value().as_ref() != saved.as_str()
                                            {
                                                cx.stop_propagation();
                                                input.update(cx, |i, cx| i.set_value(saved.clone(), w, cx));
                                            }
                                        })
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&name_in).with_size(Size::Medium).disabled(locked)),
                                    )
                                    .child(
                                        // Same height and radius as the input (32 px, 8 px).
                                        button(
                                            "settings-rename",
                                            ButtonKind::Secondary,
                                            None,
                                            t(cx, "action-save"),
                                            false,
                                            cx,
                                        )
                                        .h(px(32.))
                                        .rounded(px(8.))
                                        .when(locked, |b| b.opacity(0.5))
                                        .when(!locked, |b| {
                                            b.on_click(move |_, _, cx| {
                                                let name = name_for_save.read(cx).value().trim().to_string();
                                                if !name.is_empty() {
                                                    let id = iid.clone();
                                                    AppModels::get(cx)
                                                        .instances
                                                        .update(cx, |l, cx| l.rename(&id, name, cx));
                                                }
                                            })
                                        }),
                                    ),
                            )
                            .child(label(t(cx, "inst-settings-group")))
                            .child(
                                div()
                                    .id("settings-group")
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .h(px(34.))
                                    .px(px(10.))
                                    .rounded(px(8.))
                                    .bg(c.surface2)
                                    .border_1()
                                    .border_color(c.border)
                                    .cursor_pointer()
                                    .child(icon(IconName::Folder, 14., c.muted))
                                    .child(div().flex_1().child(group_label))
                                    .child(icon(IconName::ChevronDown, 14., c.muted))
                                    .when(!locked, |d| {
                                        d.on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                                let mut entries = Vec::new();
                                                for g in groups.iter() {
                                                    let gid = g.id.clone();
                                                    let iid = iid_group.clone();
                                                    let label: SharedString = if g.id.is_empty() {
                                                        t(cx, "library-ungrouped")
                                                    } else {
                                                        g.name.clone().into()
                                                    };
                                                    entries.push(MenuEntry::item(
                                                        IconName::Folder,
                                                        label,
                                                        move |_, _, cx| {
                                                            let target = (!gid.is_empty()).then(|| gid.clone());
                                                            AppModels::get(cx)
                                                                .instances
                                                                .update(cx, |l, cx| l.set_group(&iid, target, cx));
                                                        },
                                                    ));
                                                }
                                                if !groups.iter().any(|g| g.id.is_empty()) {
                                                    let iid = iid_group.clone();
                                                    entries.push(MenuEntry::item(
                                                        IconName::Folder,
                                                        t(cx, "library-ungrouped"),
                                                        move |_, _, cx| {
                                                            AppModels::get(cx)
                                                                .instances
                                                                .update(cx, |l, cx| l.set_group(&iid, None, cx));
                                                        },
                                                    ));
                                                }
                                                this.open_menu(
                                                    point(ev.position.x, ev.position.y + px(14.)),
                                                    entries,
                                                    cx,
                                                );
                                            }),
                                        )
                                    }),
                            ),
                    ),
            )
            .child(label(t(cx, "inst-settings-notes")))
            .child(Textarea::new(&notes_in).h(px(110.)).disabled(locked))
            .child(
                div()
                    .flex()
                    .gap(px(24.))
                    .pt(px(6.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(ta(cx, "inst-settings-created", crate::args![("date", created)]))
                    .child(
                        div()
                            .id("settings-folder")
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(6.))
                            .cursor_pointer()
                            .child(icon(IconName::FolderOpen, 13., c.muted))
                            .child(div().truncate().child(dir_text))
                            .on_click(move |_, _, cx| {
                                if let Some(d) = &dir {
                                    cx.open_with_system(d);
                                }
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_settings_java(
        &mut self,
        inst: &InstanceVm,
        st: &Entity<SettingsState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let global = cx.global::<crate::settings::AppSettings>().config.java.clone();
        let cfg = inst.config.as_deref().cloned();
        let java_cfg = cfg.as_ref().map(|c| c.java.clone()).unwrap_or_default();
        let locked = inst.read_only || cfg.is_none();
        let required = java_cfg.major.unwrap_or(inst.java);
        let java8_only = hermes_java::requires_java8_only(inst.loader, &inst.mc_version);
        let prefs = SelectPrefs { java8_only, ..SelectPrefs::default() };
        let (javas, detecting, ram, mods, jvm_errors, memory, args_in, env_key, env_value) = {
            let s = st.read(cx);
            (
                s.javas.clone().unwrap_or_default(),
                s.detecting,
                s.system_ram_mb,
                s.mod_count,
                s.jvm_errors.clone(),
                s.memory.clone(),
                s.args.clone(),
                s.env_key.clone(),
                s.env_value.clone(),
            )
        };
        let recommended = hermes_java::select_for(required, &javas, &prefs);
        let selected_path = match java_cfg.mode {
            JavaMode::Path => java_cfg.path.clone(),
            _ => None,
        };
        let i18n = cx.global::<I18n>();

        // --- Java installation
        let override_java = java_cfg.mode == JavaMode::Path;
        let iid = inst.id.clone();
        let rec_path = recommended.as_ref().map(|j| j.path.clone());
        let java_switch = override_switch("java-override", override_java, locked, cx, move |on, cx| {
            let p = rec_path.clone();
            edit(&iid, cx, move |c| {
                if on {
                    c.java.mode = JavaMode::Path;
                    if c.java.path.is_none() {
                        c.java.path = p;
                    }
                } else {
                    c.java.mode = JavaMode::Managed;
                    c.java.path = None;
                }
            })
        });
        let mut java_rows: Vec<AnyElement> = Vec::new();
        {
            let active = !override_java;
            java_rows.push(
                div()
                    .id("java-managed")
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if active { c.accent } else { c.border })
                    .when(active, |d| d.bg(c.accent_soft))
                    .child(radio_dot(active, &c))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                                cx,
                                "java-managed-title",
                                crate::args![("major", i64::from(required))],
                            )))
                            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "java-managed-desc"))),
                    )
                    .when(!locked, |d| {
                        let iid = inst.id.clone();
                        d.cursor_pointer().on_click(move |_, _, cx| {
                            edit(&iid, cx, |c| {
                                c.java.mode = JavaMode::Managed;
                                c.java.path = None;
                            })
                        })
                    })
                    .into_any_element(),
            );
        }
        for (i, j) in javas.iter().enumerate() {
            let active = override_java && selected_path.as_ref() == Some(&j.path);
            let compat = hermes_java::check_compatibility(required, j, &prefs);
            let is_rec = recommended.as_ref().is_some_and(|r| r.path == j.path);
            let badge: Option<AnyElement> = match &compat {
                Compatibility::Blocked(issue) => {
                    Some(wrapping_tag(i18n.message(&issue.message()), c.danger, c.danger_soft).into_any_element())
                }
                Compatibility::Warning(w) if !w.is_empty() => {
                    Some(wrapping_tag(i18n.message(&w[0].message()), c.warning, c.warning_soft).into_any_element())
                }
                _ if is_rec => Some(tag(t(cx, "java-recommended"), None, c.success, c.success_soft).into_any_element()),
                _ => None,
            };
            let source: SharedString =
                j.sources().map(|s| i18n.message(&s.message())).collect::<Vec<_>>().join(", ").into();
            let path = j.path.clone();
            let iid = inst.id.clone();
            let blocked = compat.is_blocked();
            java_rows.push(
                div()
                    .id(("java-row", i))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if active { c.accent } else { c.border })
                    .when(active, |d| d.bg(c.accent_soft))
                    .child(radio_dot(active, &c))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!("{} {}", j.vendor, j.version)),
                                    )
                                    .when_some(badge, |d, b| d.child(div().min_w_0().max_w_full().child(b))),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c.muted)
                                    .child(format!("{:?} · {source}", j.arch).to_lowercase()),
                            ),
                    )
                    .child(
                        div()
                            .max_w(px(320.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(c.subtle)
                            .child(j.home.display().to_string()),
                    )
                    .when(!locked && !blocked, |d| {
                        d.cursor_pointer().on_click(move |_, _, cx| {
                            let p = path.clone();
                            edit(&iid, cx, move |c| {
                                c.java.mode = JavaMode::Path;
                                c.java.path = Some(p);
                            })
                        })
                    })
                    .into_any_element(),
            );
        }
        if let Some(p) = selected_path.as_ref().filter(|p| !javas.iter().any(|j| &j.path == *p)) {
            java_rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(c.accent)
                    .bg(c.accent_soft)
                    .child(radio_dot(true, &c))
                    .child(div().flex_1().truncate().child(p.display().to_string()))
                    .into_any_element(),
            );
        }
        let st_detect = st.clone();
        let iid_browse = inst.id.clone();
        let java_card = card(&c)
            .child(card_header(
                t(cx, "java-install-title"),
                ta(
                    cx,
                    "java-install-desc",
                    crate::args![
                        ("version", inst.mc_version.clone()),
                        ("major", i64::from(required)),
                        ("count", javas.len() as i64)
                    ],
                ),
                Some(java_switch),
                &c,
            ))
            .children(java_rows)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        button(
                            "java-detect",
                            ButtonKind::Ghost,
                            Some(IconName::ScanSearch),
                            if detecting { t(cx, "java-detecting") } else { t(cx, "java-detect") },
                            false,
                            cx,
                        )
                        .on_click(move |_, _, cx| st_detect.update(cx, |s, cx| s.detect(true, cx))),
                    )
                    .child(
                        button(
                            "java-browse",
                            ButtonKind::Ghost,
                            Some(IconName::FolderSearch),
                            t(cx, "java-browse"),
                            false,
                            cx,
                        )
                        .when(!locked, |b| {
                            b.on_click(cx.listener(move |_, _, _, cx| {
                                let rx = cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: false,
                                    prompt: None,
                                });
                                let iid = iid_browse.clone();
                                cx.spawn(async move |_, cx| {
                                    if let Ok(Ok(Some(paths))) = rx.await
                                        && let Some(p) = paths.into_iter().next()
                                    {
                                        cx.update(|cx| {
                                            edit(&iid, cx, move |c| {
                                                c.java.mode = JavaMode::Path;
                                                c.java.path = Some(p);
                                            })
                                        });
                                    }
                                })
                                .detach();
                            }))
                        }),
                    ),
            );

        // --- Memory
        let override_mem = java_cfg.max_memory_mb.is_some() || java_cfg.min_memory_mb.is_some();
        let min = java_cfg.min_memory_mb.unwrap_or(global.min_memory_mb);
        let max = java_cfg.max_memory_mb.unwrap_or(global.max_memory_mb);
        let iid_mem = inst.id.clone();
        let mem_switch = override_switch("mem-override", override_mem, locked, cx, move |on, cx| {
            edit(&iid_mem, cx, move |c| {
                if on {
                    c.java.min_memory_mb = Some(min);
                    c.java.max_memory_mb = Some(max);
                } else {
                    c.java.min_memory_mb = None;
                    c.java.max_memory_mb = None;
                }
            })
        });
        let (rec_min, rec_max) = hermes_java::recommend_memory(ram.unwrap_or(0), mods.unwrap_or(0));
        let issues = hermes_java::validate_memory(min, max, ram, false);
        let gb = |mb: u64| i18n.number(mb as f64 / 1024., 1);
        let (min_input, max_input) = {
            let s = st.read(cx);
            (s.min_input.clone(), s.max_input.clone())
        };
        let mem_field = |label: SharedString, input: &Entity<InputState>| {
            div().flex().flex_col().gap(px(4.)).child(div().text_size(px(12.)).text_color(c.muted).child(label)).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().w(px(92.)).child(Input::new(input).disabled(locked || !override_mem)))
                    .child(div().text_color(c.muted).child("MB")),
            )
        };
        let ram_text = ram.map(|r| format!("{} GB", gb(r))).unwrap_or_else(|| "—".into());
        let iid_rec = inst.id.clone();
        let issue_rows: Vec<AnyElement> = issues
            .iter()
            .map(|i| {
                let fg = if i.severity == hermes_java::Severity::Error { c.danger } else { c.warning };
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(fg)
                    .child(icon(IconName::TriangleAlert, 13., fg))
                    .child(i18n.message(&i.message()))
                    .into_any_element()
            })
            .collect();
        let mem_card = card(&c)
            .child(card_header(
                t(cx, "memory-title"),
                ta(cx, "memory-desc", crate::args![("ram", ram_text)]),
                Some(mem_switch),
                &c,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(18.))
                    .child(div().flex_1().child(Slider::new(&memory).disabled(locked || !override_mem)))
                    .child(
                        div()
                            .flex()
                            .gap(px(14.))
                            .child(mem_field(t(cx, "memory-min"), &min_input))
                            .child(mem_field(t(cx, "memory-max"), &max_input)),
                    ),
            )
            .children(issue_rows)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(icon(IconName::Sparkles, 14., c.success))
                    .child(div().flex_1().min_w_0().child(ta(
                        cx,
                        "memory-recommendation",
                        crate::args![
                            ("mods", i64::from(mods.unwrap_or(0))),
                            ("min", gb(rec_min as u64)),
                            ("max", gb(rec_max as u64))
                        ],
                    )))
                    .child(
                        button(
                            "memory-apply-rec",
                            ButtonKind::Ghost,
                            None,
                            t(cx, "memory-apply-recommendation"),
                            true,
                            cx,
                        )
                        .when(!locked, |b| {
                            b.on_click(cx.listener(move |_, _, _, cx| {
                                edit(&iid_rec, cx, move |c| {
                                    c.java.min_memory_mb = Some(rec_min);
                                    c.java.max_memory_mb = Some(rec_max);
                                })
                            }))
                        }),
                    ),
            );

        // --- GC
        let gc = java_cfg.gc.unwrap_or(global.gc);
        let override_gc = java_cfg.gc.is_some();
        let iid_gc = inst.id.clone();
        let gc_switch = override_switch("gc-override", override_gc, locked, cx, move |on, cx| {
            edit(&iid_gc, cx, move |c| c.java.gc = on.then_some(gc))
        });
        let presets = [
            (GcPreset::G1, "gc-g1", "gc-g1-desc"),
            (GcPreset::ZgcGenerational, "gc-zgc", "gc-zgc-desc"),
            (GcPreset::Shenandoah, "gc-shenandoah", "gc-shenandoah-desc"),
            (GcPreset::Custom, "gc-custom", "gc-custom-desc"),
        ];
        let gc_cards: Vec<AnyElement> = presets
            .into_iter()
            .enumerate()
            .map(|(i, (p, title, desc))| {
                let active = gc == p;
                let iid = inst.id.clone();
                div()
                    .id(("gc-card", i))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w_0()
                    .gap(px(4.))
                    .min_h(px(64.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if active { c.accent } else { c.border })
                    .when(active, |d| d.bg(c.accent_soft))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(radio_dot(active, &c))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, title))),
                    )
                    .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, desc)))
                    .when(!locked && override_gc, |d| {
                        d.cursor_pointer().on_click(move |_, _, cx| edit(&iid, cx, move |c| c.java.gc = Some(p)))
                    })
                    .into_any_element()
            })
            .collect();
        let gc_notes: Vec<AnyElement> = recommended
            .as_ref()
            .map(|j| hermes_java::gc_flags_for(gc, j, max).notes)
            .unwrap_or_default()
            .iter()
            .map(|n| {
                div().text_size(px(12.)).text_color(c.warning).child(i18n.message(&n.message())).into_any_element()
            })
            .collect();
        let gc_card = card(&c)
            .child(card_header(t(cx, "gc-title"), t(cx, "gc-desc"), Some(gc_switch), &c))
            .child(div().flex().gap(px(10.)).children(gc_cards))
            .children(gc_notes);

        // --- Extra arguments + env
        let args_text = args_in.read(cx).value().to_string();
        let args = split_args(&args_text);
        let lines = arg_lines(&args_text);
        let mut arg_errors: Vec<(usize, SharedString)> = Vec::new();
        if let Some(dir) = inst.dir.as_ref() {
            let report = hermes_java::sanitize_jvm_args(&args, dir);
            for r in &report.removed {
                let line = args.iter().position(|a| a == &r.arg).and_then(|i| lines.get(i).copied()).unwrap_or(0);
                arg_errors.push((line, i18n.message(&r.message()).into()));
            }
        }
        for conflict in hermes_java::find_conflicts(&args, true, gc != GcPreset::Custom) {
            let line =
                args.iter().position(|a| conflict.args.contains(a)).and_then(|i| lines.get(i).copied()).unwrap_or(0);
            arg_errors.push((line, i18n.message(&conflict.message()).into()));
        }
        for (idx, msg) in &jvm_errors {
            arg_errors.push((lines.get(idx.saturating_sub(1)).copied().unwrap_or(0), msg.clone()));
        }
        let error_rows: Vec<AnyElement> = arg_errors
            .iter()
            .map(|(line, msg)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c.danger)
                    .child(icon(IconName::CircleX, 13., c.danger))
                    .child(if *line > 0 {
                        ta(cx, "args-line-error", crate::args![("line", *line as i64), ("message", msg.to_string())])
                    } else {
                        msg.clone()
                    })
                    .into_any_element()
            })
            .collect();
        let check_java = match java_cfg.mode {
            JavaMode::Path => java_cfg.path.clone(),
            _ => recommended.as_ref().map(|j| j.path.clone()),
        };
        let st_check = st.clone();
        let env: Vec<(String, String)> = cfg
            .as_ref()
            .map(|c| c.launch.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        let env_rows: Vec<AnyElement> =
            env.iter()
                .enumerate()
                .map(|(i, (k, v))| {
                    let iid = inst.id.clone();
                    let key = k.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(36.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .bg(c.rail)
                        .border_1()
                        .border_color(c.border)
                        .child(div().w(px(260.)).truncate().child(k.clone()))
                        .child(div().text_color(c.subtle).child("="))
                        .child(div().flex_1().truncate().child(v.clone()))
                        .when(!locked, |d| {
                            d.child(
                                crate::ui::widgets::icon_button(("env-remove", i), IconName::X, 24., false, cx)
                                    .on_click(move |_, _, cx| {
                                        let key = key.clone();
                                        edit(&iid, cx, move |c| {
                                            c.launch.env.remove(&key);
                                        })
                                    }),
                            )
                        })
                        .into_any_element()
                })
                .collect();
        let iid_env = inst.id.clone();
        let (ek, ev) = (env_key.clone(), env_value.clone());
        let global_args = global.extra_jvm_args.join(" ");
        let args_card = card(&c)
            .child(card_header(t(cx, "args-title"), t(cx, "args-desc"), None, &c))
            .when(!global_args.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(c.subtle).child(ta(
                    cx,
                    "args-global",
                    crate::args![("args", global_args.clone())],
                )))
            })
            .child(Textarea::new(&args_in).h(px(96.)).disabled(locked))
            .children(error_rows)
            .child(
                div().flex().child(
                    button("args-check", ButtonKind::Ghost, Some(IconName::ShieldCheck), t(cx, "args-check"), true, cx)
                        .when_some(check_java, |b, java| {
                            b.on_click(move |_, _, cx| {
                                st_check.update(cx, |s, cx| s.validate_with_jvm(java.clone(), cx))
                            })
                        }),
                ),
            )
            .child(div().pt(px(6.)).text_size(px(12.)).text_color(c.muted).child(t(cx, "env-title")))
            .children(env_rows)
            .when(!locked, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().w(px(260.)).child(Input::new(&env_key)))
                        .child(div().text_color(c.subtle).child("="))
                        .child(div().flex_1().child(Input::new(&env_value)))
                        .child(
                            button("env-add", ButtonKind::Secondary, Some(IconName::Plus), t(cx, "env-add"), false, cx)
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    let key = ek.read(cx).value().trim().to_string();
                                    let value = ev.read(cx).value().to_string();
                                    if key.is_empty() || key.contains(['=', '\0']) {
                                        return;
                                    }
                                    ek.update(cx, |i, cx| i.set_value("", window, cx));
                                    ev.update(cx, |i, cx| i.set_value("", window, cx));
                                    edit(&iid_env, cx, move |c| {
                                        c.launch.env.insert(key, value);
                                    })
                                })),
                        ),
                )
            });

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(java_card)
            .child(mem_card)
            .child(gc_card)
            .child(args_card)
            .into_any_element()
    }

    fn render_settings_sandbox(
        &mut self,
        inst: &InstanceVm,
        st: &Entity<SettingsState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let cfg = inst.config.as_deref().cloned();
        let sandbox = cfg.as_ref().map(|c| c.sandbox.clone()).unwrap_or_default();
        let profile = cfg.as_ref().map(|c| c.sandbox.profile).unwrap_or(inst.sandbox);
        let policy: SandboxPolicy = sandbox.resolve();
        let locked = inst.read_only || cfg.is_none();
        let off_confirm = st.read(cx).off_confirm;

        // Status card.
        let status = card(&c).child(
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(40.))
                        .rounded(px(10.))
                        .bg(if profile == SandboxProfile::Off { c.danger_soft } else { c.success_soft })
                        .child(icon(
                            if profile == SandboxProfile::Off { IconName::ShieldOff } else { IconName::ShieldCheck },
                            20.,
                            if profile == SandboxProfile::Off { c.danger } else { c.success },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(
                            if profile == SandboxProfile::Off {
                                t(cx, "sandbox-status-off")
                            } else {
                                t(cx, "sandbox-status-on")
                            },
                        ))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(c.muted)
                                .child(t(cx, if cfg!(windows) { "sandbox-tech-windows" } else { "sandbox-tech-unix" })),
                        ),
                ),
        );

        // Advisory (docs/02 §6.7): Minecraft2Shell on versions before 26.1 (to be confirmed by the feed).
        let affected =
            matches!(hermes_instance::keys::compare_versions(&inst.mc_version, "26.1"), Some(std::cmp::Ordering::Less));
        let advisory = affected.then(|| {
            let inst2 = inst.clone();
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(16.))
                .py(px(12.))
                .rounded(px(12.))
                .bg(c.warning_soft)
                .border_1()
                .border_color(c.warning)
                .child(icon(IconName::TriangleAlert, 18., c.warning))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                            cx,
                            "advisory-title",
                            crate::args![("version", inst.mc_version.clone())],
                        )))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "advisory-body"))),
                )
                .when(!locked, |d| {
                    d.child(
                        button(
                            "advisory-disable-packs",
                            ButtonKind::Secondary,
                            None,
                            t(cx, "advisory-action"),
                            true,
                            cx,
                        )
                        .on_click(move |_, _, cx| disable_server_packs(&inst2, cx)),
                    )
                })
        });

        // Profile cards.
        let profiles = [
            (SandboxProfile::Strict, IconName::ShieldCheck, "sandbox-profile-strict", "sandbox-profile-strict-desc"),
            (SandboxProfile::Balanced, IconName::Shield, "sandbox-profile-balanced", "sandbox-profile-balanced-desc"),
            (SandboxProfile::Off, IconName::ShieldOff, "sandbox-profile-off", "sandbox-profile-off-desc"),
        ];
        let cards: Vec<AnyElement> = profiles
            .into_iter()
            .enumerate()
            .map(|(i, (p, glyph, title, desc))| {
                let active = profile == p;
                let fg = if p == SandboxProfile::Off {
                    c.danger
                } else if p == SandboxProfile::Strict {
                    c.success
                } else {
                    c.accent
                };
                let iid = inst.id.clone();
                let st2 = st.clone();
                div()
                    .id(("sandbox-profile", i))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w_0()
                    .gap(px(6.))
                    .h(px(96.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if active { c.accent } else { c.border })
                    .when(active, |d| d.bg(c.accent_soft))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(glyph, 16., fg))
                            .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t(cx, title)))
                            .child(radio_dot(active, &c)),
                    )
                    .child(div().text_size(px(12.)).text_color(c.muted).line_clamp(3).child(t(cx, desc)))
                    .when(!locked && !active, |d| {
                        d.cursor_pointer().on_click(move |_, _, cx| {
                            if p == SandboxProfile::Off {
                                // Turning the sandbox off needs an explicit confirmation (design system §1.4).
                                st2.update(cx, |s, cx| {
                                    s.off_confirm = true;
                                    cx.notify();
                                });
                            } else {
                                edit(&iid, cx, move |c| c.sandbox.profile = p);
                            }
                        })
                    })
                    .into_any_element()
            })
            .collect();
        let st_cancel = st.clone();
        let st_ok = st.clone();
        let iid_off = inst.id.clone();
        let confirm = off_confirm.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(c.danger_soft)
                .border_1()
                .border_color(c.danger)
                .child(icon(IconName::TriangleAlert, 16., c.danger))
                .child(div().flex_1().text_size(px(12.)).child(t(cx, "sandbox-off-confirm")))
                .child(
                    button("sandbox-off-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), true, cx).on_click(
                        move |_, _, cx| {
                            st_cancel.update(cx, |s, cx| {
                                s.off_confirm = false;
                                cx.notify();
                            })
                        },
                    ),
                )
                .child(
                    button(
                        "sandbox-off-ok",
                        ButtonKind::Secondary,
                        Some(IconName::ShieldOff),
                        t(cx, "sandbox-off-ok"),
                        true,
                        cx,
                    )
                    .on_click(move |_, _, cx| {
                        st_ok.update(cx, |s, cx| {
                            s.off_confirm = false;
                            cx.notify();
                        });
                        edit(&iid_off, cx, |c| c.sandbox.profile = SandboxProfile::Off);
                    }),
                )
        });
        let profile_card = card(&c)
            .child(card_header(t(cx, "sandbox-profile-title"), t(cx, "sandbox-profile-desc"), None, &c))
            .child(div().flex().gap(px(10.)).children(cards))
            .when_some(confirm, |d, x| d.child(x));

        // Permissions: effective value, where it comes from, an override menu and a reset.
        // Overriding never depends on the profile (only on the instance being editable).
        let overrides = sandbox.overrides.clone();
        let profile_name = t(cx, profile_label_id(profile));
        let perm_label = |p: Permission, cx: &App| -> (SharedString, Hsla) {
            match p {
                Permission::Allow => (t(cx, "perm-allow"), c.muted),
                Permission::Ask => (t(cx, "perm-ask"), c.warning),
                Permission::Deny => (t(cx, "perm-deny"), c.success),
            }
        };
        let net_label = |n: &NetworkPolicy, cx: &App| -> (SharedString, Hsla) {
            match n {
                NetworkPolicy::AllowAll => (t(cx, "perm-net-all"), c.muted),
                NetworkPolicy::ServerList => (t(cx, "perm-net-list"), c.accent),
                NetworkPolicy::Blocked => (t(cx, "perm-net-blocked"), c.success),
            }
        };
        let isolated = profile != SandboxProfile::Off;
        let source = |overridden: bool| if overridden { PermSource::Override } else { PermSource::Profile };
        let mut net_notes = Vec::new();
        if cfg!(windows) && isolated && policy.network == NetworkPolicy::ServerList {
            // `hermes_launch` runs it as Blocked (LaunchWarning::ServerListUnavailable).
            net_notes.push((t(cx, "perm-network-list-windows-note"), c.warning));
        }
        let mut mic_notes = Vec::new();
        if cfg!(windows) {
            mic_notes.push((t(cx, "perm-microphone-windows-note"), c.subtle));
        }
        if profile == SandboxProfile::Strict && policy.microphone == Permission::Allow {
            mic_notes.push((t(cx, "perm-microphone-strict-note"), c.warning));
        }
        let mut loopback_notes = Vec::new();
        if isolated && policy.loopback == Permission::Allow && policy.network != NetworkPolicy::AllowAll {
            // `hermes_sandbox::loopback_exempt_for`: only with the network allowed.
            loopback_notes.push((t(cx, "perm-loopback-network-note"), c.warning));
        }
        let rows: Vec<PermRow> = vec![
            PermRow {
                glyph: IconName::FolderLock,
                title: "perm-files",
                desc: "perm-files-desc",
                value: if isolated { (t(cx, "perm-isolated"), c.success) } else { (t(cx, "perm-allow"), c.danger) },
                kind: None,
                source: PermSource::Profile,
                notes: vec![],
            },
            PermRow {
                glyph: IconName::Globe,
                title: "perm-network",
                desc: "perm-network-desc",
                value: net_label(&policy.network, cx),
                kind: Some(PermKind::Network),
                source: source(overrides.network.is_some()),
                notes: net_notes,
            },
            PermRow {
                glyph: IconName::Monitor,
                title: "perm-loopback",
                desc: "perm-loopback-desc",
                // "Ask" cannot be honoured (the exemption is set at launch): it grants nothing.
                value: perm_label(
                    if policy.loopback == Permission::Allow { Permission::Allow } else { Permission::Deny },
                    cx,
                ),
                kind: Some(PermKind::Loopback),
                source: source(overrides.loopback.is_some()),
                notes: loopback_notes,
            },
            PermRow {
                glyph: IconName::Gpu,
                title: "perm-gpu",
                desc: "perm-gpu-desc",
                value: (t(cx, "perm-allow"), c.muted),
                kind: None,
                source: PermSource::Profile,
                notes: vec![],
            },
            PermRow {
                glyph: IconName::Mic,
                title: "perm-microphone",
                desc: "perm-microphone-desc",
                // "Ask" cannot be honoured for a token capability: it grants nothing.
                value: perm_label(
                    if policy.microphone == Permission::Allow { Permission::Allow } else { Permission::Deny },
                    cx,
                ),
                kind: Some(PermKind::Microphone),
                source: source(overrides.microphone.is_some()),
                notes: mic_notes,
            },
            PermRow {
                glyph: IconName::Package,
                title: "perm-server-packs",
                desc: "perm-server-packs-desc",
                value: perm_label(policy.server_resource_packs, cx),
                kind: Some(PermKind::ServerPacks),
                source: source(overrides.server_resource_packs.is_some()),
                notes: vec![],
            },
            PermRow {
                glyph: IconName::Clipboard,
                title: "perm-clipboard",
                desc: "perm-clipboard-desc",
                value: perm_label(policy.clipboard, cx),
                kind: Some(PermKind::Clipboard),
                source: source(overrides.clipboard.is_some()),
                notes: vec![],
            },
            PermRow {
                glyph: IconName::ExternalLink,
                title: "perm-links",
                desc: "perm-links-desc",
                value: perm_label(policy.open_links, cx),
                kind: Some(PermKind::Links),
                source: source(overrides.open_links.is_some()),
                notes: vec![],
            },
            PermRow {
                glyph: IconName::Cpu,
                title: "perm-children",
                desc: "perm-children-desc",
                value: if policy.allow_child_processes {
                    (t(cx, "perm-allow"), c.danger)
                } else {
                    (t(cx, "perm-deny"), c.success)
                },
                kind: None,
                source: PermSource::Locked,
                notes: vec![],
            },
        ];
        let perm_rows: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                let PermRow { glyph, title, desc, value: (value, fg), kind, source, notes } = row;
                let editable = kind.is_some() && !locked;
                let overridden = source == PermSource::Override;
                let (source_glyph, source_text, source_fg) = match source {
                    PermSource::Profile => (
                        IconName::Shield,
                        ta(cx, "perm-source-profile", crate::args![("profile", profile_name.to_string())]),
                        c.subtle,
                    ),
                    PermSource::Override => (IconName::SlidersHorizontal, t(cx, "perm-source-override"), c.accent),
                    PermSource::Locked => (IconName::Lock, t(cx, "perm-source-locked"), c.subtle),
                };
                let iid = inst.id.clone();
                let reset_id = inst.id.clone();
                div()
                    .id(("perm-row", i))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(c.border)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(32.))
                            .rounded(px(8.))
                            .bg(if overridden { c.accent_soft } else { c.surface2 })
                            .child(icon(glyph, 15., if overridden { c.accent } else { c.muted })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().font_weight(FontWeight::MEDIUM).child(t(cx, title)))
                            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, desc)))
                            .children(notes.into_iter().map(|(text, color)| {
                                div().text_size(px(12.)).text_color(color).child(text).into_any_element()
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(11.))
                                    .text_color(source_fg)
                                    .child(icon(source_glyph, 11., source_fg))
                                    .child(source_text),
                            ),
                    )
                    .child(
                        div()
                            .id(("perm-value", i))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .when(overridden, |d| d.bg(c.surface2))
                            .child(value)
                            .when(editable, |d| {
                                let current = overrides.clone();
                                d.child(icon(IconName::ChevronDown, 13., fg))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(c.surface3))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                            if let Some(k) = kind {
                                                let entries = perm_menu(&iid, k, profile, &current, cx);
                                                this.open_menu(
                                                    point(ev.position.x - px(200.), ev.position.y + px(14.)),
                                                    entries,
                                                    cx,
                                                );
                                            }
                                        }),
                                    )
                            }),
                    )
                    .when(editable && overridden, |d| {
                        d.child(
                            crate::ui::widgets::icon_button(("perm-reset", i), IconName::RotateCcw, 26., false, cx)
                                .tooltip({
                                    let tip = t(cx, "perm-reset");
                                    move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                })
                                .on_click(move |_, _, cx| {
                                    if let Some(k) = kind {
                                        edit(&reset_id, cx, move |c| set_override(&mut c.sandbox.overrides, k, None));
                                    }
                                }),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let reset_all = (!locked && !overrides.is_empty()).then(|| {
            let iid = inst.id.clone();
            button(
                "perm-reset-all",
                ButtonKind::Secondary,
                Some(IconName::RotateCcw),
                t(cx, "perm-reset-all"),
                true,
                cx,
            )
            .on_click(move |_, _, cx| {
                edit(&iid, cx, |c| c.sandbox.overrides = hermes_core::instance::PermissionOverrides::default())
            })
            .into_any_element()
        });
        let off_note = (!isolated).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(c.warning)
                .child(icon(IconName::TriangleAlert, 13., c.warning))
                .child(t(cx, "perm-off-note"))
        });
        let perms_card = card(&c)
            .child(card_header(t(cx, "perm-title"), t(cx, "perm-desc"), reset_all, &c))
            .when_some(off_note, |d, n| d.child(n))
            .children(perm_rows);

        // Extra folders.
        let mounts: Vec<AnyElement> = sandbox
            .extra_mounts
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let iid = inst.id.clone();
                let mode = match m.mode {
                    MountMode::ReadOnly => t(cx, "mount-read-only"),
                    MountMode::WriteOnly => t(cx, "mount-write-only"),
                    MountMode::ReadWrite => t(cx, "mount-read-write"),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(40.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c.border)
                    .child(icon(IconName::Folder, 14., c.muted))
                    .child(div().max_w(px(300.)).truncate().child(m.host_path.display().to_string()))
                    .child(icon(IconName::ArrowRight, 13., c.subtle))
                    .child(div().flex_1().truncate().child(m.game_path.display().to_string()))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(mode))
                    .when(!locked, |d| {
                        d.child(
                            crate::ui::widgets::icon_button(("mount-remove", i), IconName::X, 24., false, cx).on_click(
                                move |_, _, cx| {
                                    edit(&iid, cx, move |c| {
                                        if i < c.sandbox.extra_mounts.len() {
                                            c.sandbox.extra_mounts.remove(i);
                                        }
                                    })
                                },
                            ),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let iid_mount = inst.id.clone();
        let mounts_card = card(&c)
            .child(card_header(t(cx, "mounts-title"), t(cx, "mounts-desc"), None, &c))
            .children(mounts)
            .when(!locked && profile != SandboxProfile::Off, |d| {
                d.child(
                    div().flex().child(
                        button(
                            "mount-add",
                            ButtonKind::Ghost,
                            Some(IconName::FolderPlus),
                            t(cx, "mounts-add"),
                            false,
                            cx,
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let rx = cx.prompt_for_paths(PathPromptOptions {
                                files: false,
                                directories: true,
                                multiple: false,
                                prompt: None,
                            });
                            let iid = iid_mount.clone();
                            cx.spawn(async move |_, cx| {
                                if let Ok(Ok(Some(paths))) = rx.await
                                    && let Some(p) = paths.into_iter().next()
                                {
                                    let name = p
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| "shared".into());
                                    cx.update(|cx| {
                                        edit(&iid, cx, move |c| {
                                            c.sandbox.extra_mounts.push(ExtraMount {
                                                host_path: p,
                                                game_path: std::path::PathBuf::from(format!("shared/{name}")),
                                                mode: MountMode::ReadOnly,
                                            })
                                        })
                                    });
                                }
                            })
                            .detach();
                        })),
                    ),
                )
            });

        // Scanner.
        let sc = sandbox.scanner;
        let scan_toggle = |id: &'static str,
                           label: SharedString,
                           on: bool,
                           f: fn(&mut hermes_core::instance::ScannerSettings, bool),
                           iid: String| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(toggle_switch(id).checked(on).disabled(locked).on_click(move |v, _, cx| {
                    let v = *v;
                    edit(&iid, cx, move |c| f(&mut c.sandbox.scanner, v))
                }))
                .child(label)
        };
        let scanner_card = card(&c)
            .child(card_header(
                t(cx, "scanner-title"),
                t(cx, "scanner-desc"),
                Some(
                    toggle_switch("scanner-enabled")
                        .checked(sc.enabled)
                        .disabled(locked)
                        .on_click({
                            let iid = inst.id.clone();
                            move |v, _, cx| {
                                let v = *v;
                                edit(&iid, cx, move |c| c.sandbox.scanner.enabled = v)
                            }
                        })
                        .into_any_element(),
                ),
                &c,
            ))
            .child(
                div()
                    .flex()
                    .gap(px(28.))
                    .child(scan_toggle(
                        "scanner-block",
                        t(cx, "scanner-block"),
                        sc.block_on_critical,
                        |s, v| s.block_on_critical = v,
                        inst.id.clone(),
                    ))
                    .child(scan_toggle(
                        "scanner-quarantine",
                        t(cx, "scanner-quarantine"),
                        sc.quarantine,
                        |s, v| s.quarantine = v,
                        inst.id.clone(),
                    )),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(status)
            .when_some(advisory, |d, a| d.child(a))
            .child(profile_card)
            .child(perms_card)
            .child(mounts_card)
            .child(scanner_card)
            .into_any_element()
    }
}

/// One row of the Permissions card.
struct PermRow {
    glyph: IconName,
    title: &'static str,
    desc: &'static str,
    /// Effective value and its colour.
    value: (SharedString, Hsla),
    /// `Some` when the permission can be overridden per instance.
    kind: Option<PermKind>,
    source: PermSource,
    /// Extra explanations (text, colour) under the description.
    notes: Vec<(SharedString, Hsla)>,
}

/// Where the effective value of a permission comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PermSource {
    Profile,
    Override,
    /// Always the profile's value (child processes).
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PermKind {
    Network,
    Loopback,
    Microphone,
    ServerPacks,
    Clipboard,
    Links,
}

fn profile_label_id(p: SandboxProfile) -> &'static str {
    match p {
        SandboxProfile::Strict => "sandbox-profile-strict",
        SandboxProfile::Balanced => "sandbox-profile-balanced",
        SandboxProfile::Off => "sandbox-profile-off",
    }
}

/// Value of an override, in the menu's terms.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PermChoice {
    Network(NetworkPolicy),
    Permission(Permission),
}

/// Values offered for `kind`. The microphone has no "Ask": the capability is fixed in the
/// process token at launch and there is no broker to grant it later (`hermes_sandbox::capabilities_for`).
/// Neither has "servers on this PC": the loopback exemption is set at launch
/// (`hermes_sandbox::loopback_exempt_for`).
fn perm_choices(kind: PermKind) -> Vec<(PermChoice, &'static str)> {
    match kind {
        PermKind::Network => vec![
            (PermChoice::Network(NetworkPolicy::AllowAll), "perm-net-all"),
            (PermChoice::Network(NetworkPolicy::ServerList), "perm-net-list"),
            (PermChoice::Network(NetworkPolicy::Blocked), "perm-net-blocked"),
        ],
        PermKind::Microphone | PermKind::Loopback => vec![
            (PermChoice::Permission(Permission::Allow), "perm-allow"),
            (PermChoice::Permission(Permission::Deny), "perm-deny"),
        ],
        _ => vec![
            (PermChoice::Permission(Permission::Allow), "perm-allow"),
            (PermChoice::Permission(Permission::Ask), "perm-ask"),
            (PermChoice::Permission(Permission::Deny), "perm-deny"),
        ],
    }
}

/// Current override of `kind` (`None` = profile default).
fn get_override(o: &hermes_core::instance::PermissionOverrides, kind: PermKind) -> Option<PermChoice> {
    match kind {
        PermKind::Network => o.network.clone().map(PermChoice::Network),
        PermKind::Microphone => o.microphone.map(PermChoice::Permission),
        PermKind::Loopback => o.loopback.map(PermChoice::Permission),
        PermKind::ServerPacks => o.server_resource_packs.map(PermChoice::Permission),
        PermKind::Clipboard => o.clipboard.map(PermChoice::Permission),
        PermKind::Links => o.open_links.map(PermChoice::Permission),
    }
}

/// Sets (or clears, with `None`) the override of `kind`.
fn set_override(o: &mut hermes_core::instance::PermissionOverrides, kind: PermKind, v: Option<PermChoice>) {
    let perm = |v: &Option<PermChoice>| match v {
        Some(PermChoice::Permission(p)) => Some(*p),
        _ => None,
    };
    match kind {
        PermKind::Network => {
            o.network = match v {
                Some(PermChoice::Network(n)) => Some(n),
                _ => None,
            }
        }
        PermKind::Microphone => o.microphone = perm(&v),
        PermKind::Loopback => o.loopback = perm(&v),
        PermKind::ServerPacks => o.server_resource_packs = perm(&v),
        PermKind::Clipboard => o.clipboard = perm(&v),
        PermKind::Links => o.open_links = perm(&v),
    }
}

/// Profile value of `kind`, as a menu choice.
fn profile_choice(profile: SandboxProfile, kind: PermKind) -> PermChoice {
    let p = SandboxPolicy::for_profile(profile);
    match kind {
        PermKind::Network => PermChoice::Network(p.network),
        // Only Allow grants the capability.
        PermKind::Microphone => {
            PermChoice::Permission(if p.microphone == Permission::Allow { Permission::Allow } else { Permission::Deny })
        }
        PermKind::Loopback => {
            PermChoice::Permission(if p.loopback == Permission::Allow { Permission::Allow } else { Permission::Deny })
        }
        PermKind::ServerPacks => PermChoice::Permission(p.server_resource_packs),
        PermKind::Clipboard => PermChoice::Permission(p.clipboard),
        PermKind::Links => PermChoice::Permission(p.open_links),
    }
}

/// Override menu of one permission: a caption with the profile's value, "Use profile default"
/// (clears the override) and the values; the current choice carries a check mark.
fn perm_menu(
    instance_id: &str,
    kind: PermKind,
    profile: SandboxProfile,
    overrides: &hermes_core::instance::PermissionOverrides,
    cx: &mut Context<HermesApp>,
) -> Vec<MenuEntry> {
    let current = get_override(overrides, kind);
    let choices = perm_choices(kind);
    let default = profile_choice(profile, kind);
    let default_label = choices.iter().find(|(c, _)| *c == default).map(|(_, l)| t(cx, l)).unwrap_or_default();
    let mark = |on: bool| if on { IconName::CircleCheck } else { IconName::Circle };
    let profile_name = t(cx, profile_label_id(profile));
    let mut entries = vec![MenuEntry::Header(ta(
        cx,
        "perm-profile-default",
        crate::args![("profile", profile_name.to_string()), ("value", default_label.to_string())],
    ))];
    let reset_id = instance_id.to_owned();
    entries.push(MenuEntry::item(mark(current.is_none()), t(cx, "perm-reset"), move |_, _, cx| {
        edit(&reset_id, cx, move |c| set_override(&mut c.sandbox.overrides, kind, None))
    }));
    entries.push(MenuEntry::Separator);
    for (choice, label) in choices {
        let id = instance_id.to_owned();
        let selected = current.as_ref() == Some(&choice);
        entries.push(MenuEntry::item(mark(selected), t(cx, label), move |_, _, cx| {
            let v = choice.clone();
            edit(&id, cx, move |c| set_override(&mut c.sandbox.overrides, kind, Some(v)))
        }));
    }
    entries
}

/// Advisory action: server resource packs off for every server of the instance and in the
/// instance policy.
fn disable_server_packs(inst: &InstanceVm, cx: &mut App) {
    edit(&inst.id, cx, |c| c.sandbox.overrides.server_resource_packs = Some(Permission::Deny));
    let (Some(dir), Some(game)) = (inst.dir.clone(), inst.game_dir()) else { return };
    let task = crate::rt::spawn_blocking(cx, move || -> Result<(), hermes_instance::InstanceError> {
        let mut list = hermes_instance::ServerList::load(&game)?;
        list.set_accept_textures_all(hermes_instance::TexturePolicy::Disabled);
        list.save(&dir, &game)
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            let toasts = AppModels::get(cx).toasts;
            match result {
                Ok(Ok(())) => {
                    toasts.update(cx, |t, cx| {
                        t.push(
                            crate::services::ToastKind::Success,
                            Message::new("toast-server-packs-disabled"),
                            None,
                            cx,
                        )
                    });
                }
                Ok(Err(e)) => {
                    let err = crate::services::user_error(&e);
                    toasts.update(cx, |t, cx| t.error(&err, cx));
                }
                Err(_) => {}
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_typed_memory() {
        assert_eq!(parse_memory_mb("6144"), Some(6144));
        assert_eq!(parse_memory_mb(" 6.144 MB "), Some(6144));
        assert_eq!(parse_memory_mb("6 GB"), Some(6144));
        assert_eq!(parse_memory_mb("1,5g"), Some(1536));
        assert_eq!(parse_memory_mb(""), None);
        assert_eq!(parse_memory_mb("abc"), None);
        assert_eq!(parse_memory_mb("6.5"), None);
        assert_eq!(parse_memory_mb("-1g"), None);
    }

    #[test]
    fn typed_memory_is_clamped_and_ordered() {
        assert_eq!(apply_memory((1024, 4096), true, 6000, 16384), (6000, 6000));
        assert_eq!(apply_memory((2048, 4096), false, 1024, 16384), (1024, 1024));
        assert_eq!(apply_memory((1024, 4096), false, 99999, 16384), (1024, 16384));
        assert_eq!(apply_memory((1024, 4096), true, 1, 16384), (512, 4096));
    }

    #[test]
    fn splits_arguments_and_lines() {
        let text = "-XX:+UseG1GC -Xss2m\n\n-Dfoo=\"a b\"";
        assert_eq!(split_args(text), vec!["-XX:+UseG1GC", "-Xss2m", "-Dfoo=a b"]);
        assert_eq!(arg_lines(text), vec![1, 1, 3]);
        assert_eq!(round_mb(1000.), 1024);
        assert_eq!(round_mb(100.), 512);
    }

    #[test]
    fn permission_overrides_round_trip_and_microphone_has_no_ask() {
        use hermes_core::instance::PermissionOverrides;
        let mut o = PermissionOverrides::default();
        set_override(&mut o, PermKind::Microphone, Some(PermChoice::Permission(Permission::Allow)));
        set_override(&mut o, PermKind::Network, Some(PermChoice::Network(NetworkPolicy::Blocked)));
        assert_eq!(o.microphone, Some(Permission::Allow));
        assert_eq!(get_override(&o, PermKind::Network), Some(PermChoice::Network(NetworkPolicy::Blocked)));
        assert_eq!(o.count(), 2);
        set_override(&mut o, PermKind::Microphone, None);
        set_override(&mut o, PermKind::Network, None);
        assert!(o.is_empty());
        let mic: Vec<_> = perm_choices(PermKind::Microphone).into_iter().map(|(c, _)| c).collect();
        assert!(!mic.contains(&PermChoice::Permission(Permission::Ask)));
        assert_eq!(perm_choices(PermKind::Clipboard).len(), 3);
        // The menu's "profile default" for the microphone is Blocked in both isolated profiles.
        for p in [SandboxProfile::Strict, SandboxProfile::Balanced] {
            assert_eq!(profile_choice(p, PermKind::Microphone), PermChoice::Permission(Permission::Deny));
        }
    }
}
