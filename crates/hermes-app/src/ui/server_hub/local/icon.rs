//! Server icons (frames 37–38): the tile drawn everywhere a local server appears, the icon
//! picker (Hermes' default server icons + "My icons" shared with instances, drag and drop or
//! "Choose file…"), and `server-icon.png` (64×64) written when the toggle is on. Pictures are
//! center-cropped to a square. Remote panel servers only ever show their own `server-icon.png`
//! (read-only): Hermes never uploads icons.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, ExternalPaths, FontWeight, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, Subscription,
    Window, div, img, linear_color_stop, linear_gradient, px,
};
use hermes_core::Localize as _;
use hermes_instance::IconSource;

use super::IconTarget;
use crate::i18n::{I18n, t, ta};
use crate::services::Services;
use crate::services::instances::GRADIENTS;
use crate::services::server_hub::local::{LocalServerVm, LocalServers};
use crate::theme::{colors, hsla};
use crate::ui::icon_picker_view::icon_art;
use crate::ui::kit::{Tone, activatable, banner, segmented};
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, button, icon, icon_button, section_label};

/// Hermes' default server icons: `(name, glyph, gradient index)`; keys are `server/<name>`.
pub const SERVER_ICONS: [(&str, IconName, usize); 16] = [
    ("grass", IconName::Trees, 7),
    ("stone", IconName::Pickaxe, 3),
    ("ore", IconName::Gem, 4),
    ("tnt", IconName::Bomb, 5),
    ("gear", IconName::Cog, 1),
    ("swords", IconName::Swords, 5),
    ("castle", IconName::Castle, 6),
    ("forest", IconName::TreePine, 7),
    ("nether", IconName::Flame, 1),
    ("end", IconName::Sparkles, 6),
    ("ice", IconName::Snowflake, 9),
    ("desert", IconName::Sun, 0),
    ("shield", IconName::Shield, 2),
    ("crown", IconName::Crown, 0),
    ("heart", IconName::Heart, 5),
    ("server", IconName::Server, 3),
];

fn server_icon(key: &str) -> Option<(IconName, usize)> {
    let name = key.strip_prefix("server/").or_else(|| key.strip_prefix("builtin/"))?;
    SERVER_ICONS.iter().find(|(n, _, _)| *n == name).map(|(_, g, i)| (*g, *i))
}

/// Default icon of a server without one (stable per id).
pub fn default_key(id: &str) -> String {
    let h = id.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    format!("server/{}", SERVER_ICONS[(h as usize) % SERVER_ICONS.len()].0)
}

/// Gradient tile with a glyph.
pub fn glyph_tile(glyph: IconName, gradient: usize, size: f32, radius: f32) -> gpui_kit::Div {
    let (from, to) = GRADIENTS[gradient % GRADIENTS.len()];
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(radius))
        .bg(linear_gradient(
            135.,
            linear_color_stop(hsla(hermes_theme::Rgba::hex(from)), 0.),
            linear_color_stop(hsla(hermes_theme::Rgba::hex(to)), 1.),
        ))
        .child(icon(glyph, size * 0.46, gpui_kit::white()))
}

/// Icon of a key: a default server icon, else the icon library (instances' icons).
pub fn key_art(key: &str, size: f32, radius: f32, cx: &App) -> AnyElement {
    match server_icon(key) {
        Some((g, i)) => glyph_tile(g, i, size, radius).into_any_element(),
        None => icon_art(Some(key), key, size, radius, cx),
    }
}

/// A local server's icon: `server-icon.png` when present, else its Hermes icon.
pub fn server_tile(vm: &LocalServerVm, size: f32, cx: &App) -> AnyElement {
    let radius = if size >= 40. { 10. } else { 8. };
    if let Some(image) = vm.icon_image.clone() {
        return img(image).size(px(size)).rounded(px(radius)).object_fit(ObjectFit::Cover).into_any_element();
    }
    let key = vm.prefs.icon.clone().unwrap_or_else(|| default_key(vm.config.id.as_str()));
    key_art(&key, size, radius, cx)
}

/// Rasterizes a default server icon to a 64×64 PNG (gradient + white glyph).
pub fn render_png(key: &str, cx: &App) -> Option<Vec<u8>> {
    use resvg::tiny_skia::{Color, GradientStop, LinearGradient, Paint, Pixmap, Point, Rect, SpreadMode, Transform};
    let (glyph, grad) = server_icon(key)?;
    let (from, to) = GRADIENTS[grad % GRADIENTS.len()];
    let size = hermes_local_servers::icon::ICON_SIZE;
    let mut pixmap = Pixmap::new(size, size)?;
    let color = |c: u32| Color::from_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, 255);
    let shader = LinearGradient::new(
        Point::from_xy(0., 0.),
        Point::from_xy(size as f32, size as f32),
        vec![GradientStop::new(0., color(from)), GradientStop::new(1., color(to))],
        SpreadMode::Pad,
        Transform::identity(),
    )?;
    let paint = Paint { shader, anti_alias: true, ..Paint::default() };
    pixmap.fill_rect(Rect::from_xywh(0., 0., size as f32, size as f32)?, &paint, Transform::identity(), None);
    let svg = cx.asset_source().load(&glyph.path()).ok().flatten()?;
    let svg = String::from_utf8_lossy(&svg).replace("currentColor", "#ffffff");
    let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default()).ok()?;
    let glyph_px = size as f32 * 0.5;
    let scale = glyph_px / tree.size().width().max(tree.size().height());
    let offset = (size as f32 - glyph_px) / 2.;
    resvg::render(&tree, Transform::from_scale(scale, scale).post_translate(offset, offset), &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}

/// The PNG to write for a key: a default icon rendered, or the library picture.
fn png_for(key: &str, cx: &App) -> Option<Vec<u8>> {
    if server_icon(key).is_some() {
        return render_png(key, cx);
    }
    let s = Services::get(cx);
    if s.mock || !s.icons.exists(key) {
        return None;
    }
    let path = s.icons.path_for(key).ok()?;
    let meta = std::fs::metadata(&path).ok()?;
    (meta.len() <= hermes_instance::icons::MAX_ICON_FILE_BYTES as u64).then(|| std::fs::read(path).ok()).flatten()
}

// ---------------------------------------------------------------------------
// Picker

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Default,
    Mine,
}

#[derive(Debug, Clone)]
struct Tile {
    key: String,
    label: String,
    custom: bool,
}

pub struct ServerIconPicker {
    target: IconTarget,
    selected: Option<String>,
    write_png: bool,
    tab: Tab,
    search: Entity<InputState>,
    tiles: Vec<Tile>,
    error: Option<SharedString>,
    busy: bool,
    name: String,
    players: String,
    _subs: Vec<Subscription>,
}

impl ServerIconPicker {
    pub fn new(target: IconTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        let ph = t(cx, "icon-picker-search");
        search.update(cx, |s, cx| s.set_placeholder(ph, window, cx));
        let subs = vec![cx.subscribe(&search, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })];
        let (selected, name, players) = match &target {
            IconTarget::Server(id) => {
                let m = LocalServers::get(cx);
                let m = m.read(cx);
                let vm = m.find(id);
                let players = vm
                    .map(|v| {
                        let online = m.runtime(&v.config.id).map(|r| r.players.len()).unwrap_or(0);
                        format!("{online}/{}", v.max_players.unwrap_or(20))
                    })
                    .unwrap_or_default();
                (
                    vm.map(|v| v.prefs.icon.clone().unwrap_or_else(|| default_key(v.config.id.as_str()))),
                    vm.map(|v| v.config.name.clone()).unwrap_or_default(),
                    players,
                )
            }
            IconTarget::Wizard => (Some("server/grass".to_owned()), String::new(), "0/10".to_owned()),
        };
        let mut this = Self {
            target,
            selected,
            write_png: true,
            tab: Tab::All,
            search,
            tiles: Vec::new(),
            error: None,
            busy: false,
            name,
            players,
            _subs: subs,
        };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let mut tiles: Vec<Tile> = SERVER_ICONS
            .iter()
            .map(|(n, _, _)| Tile {
                key: format!("server/{n}"),
                label: t(cx, &format!("local-icon-{n}")).to_string(),
                custom: false,
            })
            .collect();
        let services = Services::get(cx);
        if services.mock {
            tiles.push(Tile { key: "custom/logo-familia".into(), label: "logo-familia.png".into(), custom: true });
            tiles.push(Tile { key: "custom/spawn-2025".into(), label: "spawn-2025.jpg".into(), custom: true });
            self.tiles = tiles;
            return;
        }
        let icons = services.icons.clone();
        let task = crate::rt::spawn_blocking(cx, move || {
            icons
                .list(IconSource::Custom)
                .unwrap_or_default()
                .into_iter()
                .map(|e| {
                    let label = e
                        .original_name
                        .clone()
                        .unwrap_or_else(|| e.key.rsplit('/').next().unwrap_or_default().to_owned());
                    Tile { key: e.key, label, custom: true }
                })
                .collect::<Vec<_>>()
        });
        self.tiles = tiles;
        cx.spawn(async move |this, cx| {
            if let Ok(found) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.tiles.retain(|t| !t.custom);
                    this.tiles.extend(found);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn import_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if Services::get(cx).mock {
            return;
        }
        self.busy = true;
        self.error = None;
        let icons = Services::get(cx).icons.clone();
        let task = crate::rt::spawn_blocking(cx, move || -> Result<String, hermes_instance::InstanceError> {
            let meta = std::fs::metadata(&path)
                .map_err(|e| hermes_instance::InstanceError::Io { path: path.clone(), source: e })?;
            if meta.len() > hermes_instance::icons::MAX_ICON_FILE_BYTES as u64 {
                return Err(hermes_instance::InstanceError::Image("too large".into()));
            }
            let bytes = std::fs::read(&path)
                .map_err(|e| hermes_instance::InstanceError::Io { path: path.clone(), source: e })?;
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            icons.import_custom(&bytes, &name)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(Ok(key)) => {
                        this.selected = Some(key);
                        this.reload(cx);
                    }
                    Ok(Err(e)) => this.error = Some(cx.global::<I18n>().message(&e.message()).into()),
                    Err(e) => this.error = Some(e.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let title = t(cx, "icon-picker-dialog-title").to_string();
        let filter = t(cx, "icon-picker-filter").to_string();
        cx.spawn(async move |this, cx| {
            let picked = rfd::AsyncFileDialog::new()
                .set_title(title)
                .add_filter(filter, &["png", "jpg", "jpeg", "webp", "gif"])
                .pick_file()
                .await;
            if let Some(f) = picked {
                let p = f.path().to_path_buf();
                let _ = this.update(cx, |this, cx| this.import_path(p, cx));
            }
        })
        .detach();
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else { return };
        let png = if self.write_png { png_for(&key, cx) } else { None };
        let shell = cx.try_global::<crate::services::missing_files::ShellHandle>().map(|s| s.0.clone());
        match self.target.clone() {
            IconTarget::Server(id) => {
                let m = LocalServers::get(cx);
                let Some(id) = hermes_core::InstanceId::parse(&id) else { return };
                let write = self.write_png;
                let mock = m.read(cx).mock;
                let r = if mock && write {
                    // Mock: no library files; the default icons still render.
                    m.update(cx, |m, cx| m.set_icon(&id, Some(key.clone()), png.clone(), png.is_some(), cx))
                } else {
                    m.update(cx, |m, cx| m.set_icon(&id, Some(key.clone()), png.clone(), write, cx))
                };
                if let Err(e) = r {
                    self.error = Some(cx.global::<I18n>().message(&e.message).into());
                    cx.notify();
                    return;
                }
            }
            IconTarget::Wizard => {
                if let Some(shell) = &shell {
                    let wizard = shell
                        .upgrade()
                        .and_then(|app| super::super::hub_ui(app.read(cx), cx))
                        .and_then(|st| st.read(cx).local.wizard.clone());
                    if let Some(w) = wizard {
                        w.update(cx, |w, cx| w.set_icon(key.clone(), png.clone(), cx));
                    }
                }
            }
        }
        let _ = window;
        if let Some(shell) = shell {
            let _ = shell.update(cx, super::close_dialog);
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(shell) = cx.try_global::<crate::services::missing_files::ShellHandle>().map(|s| s.0.clone()) {
            let _ = shell.update(cx, super::close_dialog);
        }
    }

    fn tile_el(&self, i: usize, tile: &Tile, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let active = self.selected.as_deref() == Some(tile.key.as_str());
        let key = tile.key.clone();
        let el = div()
            .id(("server-icon-tile", i))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .w(px(84.))
            .h(px(100.))
            .pt(px(6.))
            .px(px(4.))
            .rounded(px(10.))
            .border_1()
            .border_color(if active { c.accent } else { gpui_kit::transparent_black() })
            .when(active, |d| d.bg(c.accent_soft))
            .when(!active, |d| d.hover(move |s| s.bg(c.surface2)))
            .cursor_pointer()
            .child(key_art(&tile.key, 56., 12., cx))
            .child(
                div()
                    .w_full()
                    .text_size(px(11.))
                    .text_center()
                    .line_clamp(2)
                    .text_color(if active { c.text } else { c.muted })
                    .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(tile.label.clone()),
            );
        activatable(el, cx, move |this, _, cx| {
            this.selected = Some(key.clone());
            cx.notify();
        })
        .into_any_element()
    }

    fn section(&self, title_id: &str, custom: bool, note: Option<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let q = self.search.read(cx).value().to_lowercase();
        let tiles: Vec<(usize, Tile)> = self
            .tiles
            .iter()
            .enumerate()
            .filter(|(_, t)| t.custom == custom)
            .filter(|(_, t)| q.is_empty() || t.label.to_lowercase().contains(&q) || t.key.contains(&q))
            .map(|(i, t)| (i, t.clone()))
            .collect();
        let count = tiles.len();
        let els: Vec<AnyElement> = tiles.iter().map(|(i, t)| self.tile_el(*i, t, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, title_id)))
                    .child(div().text_size(px(12.)).text_color(c.subtle).child(count.to_string()))
                    .child(div().flex_1())
                    .when_some(note, |d, n| d.child(n)),
            )
            .child(div().flex().flex_wrap().gap(px(4.)).children(els))
            .when(count == 0 && custom, |d| {
                d.child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "icon-picker-mine-empty")))
            })
            .into_any_element()
    }
}

impl Render for ServerIconPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        let sel = self.selected.clone().unwrap_or_else(|| "server/grass".into());
        let preview = |size: f32, radius: f32, cx: &App| key_art(&sel, size, radius, cx);
        let tabs = segmented(
            "server-icon-tabs",
            [
                (Tab::All, "icon-picker-tab-all"),
                (Tab::Default, "local-icon-tab-default"),
                (Tab::Mine, "icon-picker-tab-mine"),
            ]
            .iter()
            .map(|(tab, id)| (t(cx, id), *tab == self.tab, true))
            .collect(),
            false,
            cx,
            |this, i, _, cx| {
                this.tab = [Tab::All, Tab::Default, Tab::Mine][i];
                cx.notify();
            },
        );
        let open_folder = activatable(
            div()
                .id("server-icon-open-folder")
                .text_size(px(12.))
                .text_color(c.accent)
                .cursor_pointer()
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .child(t(cx, "local-icon-open-folder")),
            cx,
            |_, _, cx| {
                let s = Services::get(cx);
                if !s.mock {
                    let dir = s.dirs.icons().join("custom");
                    let _ = std::fs::create_dir_all(&dir);
                    cx.open_with_system(&dir);
                }
            },
        )
        .into_any_element();
        let default_note =
            div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "local-icon-default-note")).into_any_element();
        let mut sections = Vec::new();
        if matches!(self.tab, Tab::All | Tab::Default) {
            sections.push(self.section("local-icon-section-default", false, Some(default_note), cx));
        }
        if matches!(self.tab, Tab::All | Tab::Mine) {
            sections.push(self.section("icon-picker-section-mine", true, Some(open_folder), cx));
        }
        if self.name.is_empty()
            && let IconTarget::Server(id) = &self.target
            && let Some(vm) = LocalServers::get(cx).read(cx).find(id)
        {
            self.name = vm.config.name.clone();
        }
        let subtitle = match &self.target {
            IconTarget::Server(_) => ta(cx, "local-icon-subtitle", crate::args![("name", self.name.clone())]),
            IconTarget::Wizard => t(cx, "local-icon-subtitle-new"),
        };
        let name: SharedString =
            if self.name.is_empty() { t(cx, "local-wizard-title") } else { self.name.clone().into() };
        let write = self.write_png;
        let multiplayer = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .w_full()
            .p(px(8.))
            .rounded(px(8.))
            .bg(gpui_kit::black())
            .child(preview(36., 4., cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(11.))
                    .child(
                        div()
                            .flex()
                            .child(div().flex_1().truncate().text_color(gpui_kit::white()).child(name))
                            .child(div().text_color(c.subtle).child(self.players.clone())),
                    )
                    .child(div().text_color(c.success).child(t(cx, "local-icon-motd-sample")))
                    .child(div().text_color(c.subtle).child("server-icon.png · 64×64")),
            );
        let error = self.error.clone();
        let body = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_start()
                    .px(px(20.))
                    .py(px(16.))
                    .border_b_1()
                    .border_color(c.border)
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t(cx, "local-icon-title")),
                            )
                            .child(div().text_size(px(12.)).text_color(c.muted).child(subtitle)),
                    )
                    .child(crate::ui::widgets::keycap("Esc", &c).mr(px(10.)))
                    .child(
                        icon_button("server-icon-close", IconName::X, 30., false, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .h(px(520.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(14.))
                            .w(px(236.))
                            .p(px(18.))
                            .border_r_1()
                            .border_color(c.border)
                            .child(section_label(t(cx, "icon-picker-preview"), &c))
                            .child(preview(112., 24., cx))
                            .child(
                                div()
                                    .flex()
                                    .items_end()
                                    .gap(px(12.))
                                    .child(preview(48., 10., cx))
                                    .child(preview(32., 8., cx))
                                    .child(preview(20., 5., cx)),
                            )
                            .child(section_label(t(cx, "local-icon-in-list"), &c))
                            .child(multiplayer)
                            .child(
                                div()
                                    .id("server-icon-drop")
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap(px(6.))
                                    .w_full()
                                    .p(px(14.))
                                    .rounded(px(12.))
                                    .bg(c.bg)
                                    .border_1()
                                    .border_dashed()
                                    .border_color(c.border_strong)
                                    .drag_over::<ExternalPaths>(move |s, _, _, _| {
                                        s.border_color(c.accent).bg(c.accent_soft)
                                    })
                                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                                        if let Some(p) = paths.paths().first() {
                                            this.import_path(p.clone(), cx);
                                        }
                                    }))
                                    .child(icon(IconName::ImageUp, 22., c.accent))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_center()
                                            .child(t(cx, "icon-picker-drop")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_center()
                                            .text_color(c.muted)
                                            .child(t(cx, "local-icon-formats")),
                                    )
                                    .child(activatable(
                                        button(
                                            "server-icon-choose",
                                            ButtonKind::Primary,
                                            Some(IconName::FolderOpen),
                                            if self.busy {
                                                t(cx, "icon-picker-importing")
                                            } else {
                                                t(cx, "icon-picker-choose")
                                            },
                                            true,
                                            cx,
                                        )
                                        .border_1()
                                        .border_color(gpui_kit::transparent_black()),
                                        cx,
                                        |this, _, cx| this.choose_file(cx),
                                    )),
                            )
                            .when_some(error, |d, e| d.child(banner(Tone::Danger, e, None, &c))),
                    )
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
                                    .gap(px(12.))
                                    .px(px(20.))
                                    .pt(px(16.))
                                    .pb(px(10.))
                                    .child(tabs)
                                    .child(div().flex_1())
                                    .child(div().w(px(200.)).child(Input::new(&self.search).prefix(icon(
                                        IconName::Search,
                                        14.,
                                        c.muted,
                                    )))),
                            )
                            .child(
                                div()
                                    .id("server-icon-grid")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .px(px(20.))
                                    .pb(px(16.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(16.))
                                    .children(sections),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(20.))
                    .py(px(14.))
                    .border_t_1()
                    .border_color(c.border)
                    .child(toggle_switch("server-icon-write").checked(write).on_click(cx.listener(
                        |this, on: &bool, _, cx| {
                            this.write_png = *on;
                            cx.notify();
                        },
                    )))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-icon-write")))
                            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "local-icon-write-desc"))),
                    )
                    .child(
                        button("server-icon-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), false, cx)
                            .tab_index(0)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(activatable(
                        button(
                            "server-icon-apply",
                            ButtonKind::Primary,
                            Some(IconName::Check),
                            t(cx, "icon-picker-apply"),
                            false,
                            cx,
                        )
                        .child(crate::ui::widgets::keycap("Enter", &c))
                        .border_1()
                        .border_color(gpui_kit::transparent_black()),
                        cx,
                        |this, w, cx| this.apply(w, cx),
                    )),
            );
        div()
            .id("server-icon-scrim")
            .absolute()
            .inset_0()
            .bg(c.overlay)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.close(cx)
            }))
            .child(
                div()
                    .id("server-icon-picker")
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(px(980.))
                    .max_w_full()
                    .rounded(px(14.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border_strong)
                    .overflow_hidden()
                    .child(body),
            )
    }
}

/// Remote panel server icon (`server-icon.png`, read-only), when the panel serves one.
pub fn remote_tile(image: Option<Arc<gpui_kit::Image>>, fallback: AnyElement, size: f32) -> AnyElement {
    match image {
        Some(i) => img(i).size(px(size)).rounded(px(8.)).object_fit(ObjectFit::Cover).into_any_element(),
        None => fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_keys_are_known_icons() {
        for id in ["survival-familia", "a", "lobby-folia-xyz1"] {
            assert!(server_icon(&default_key(id)).is_some());
        }
        assert!(server_icon("builtin/castle").is_some(), "the instance keys of the same names work too");
        assert!(server_icon("custom/x").is_none());
    }
}
