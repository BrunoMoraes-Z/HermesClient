//! Instance icon picker (prototype frame "Ícone da instância"): tabs All/Default/Modpacks/My icons,
//! search, preview in three sizes, drag and drop or "Choose file…" (native dialog) imported through
//! `IconLibrary::import_custom`, and "Restore modpack icon". Tiles have a fixed height.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, ExternalPaths, FontWeight, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, Subscription,
    Window, div, img, px,
};
use hermes_core::{Locale, Localize as _};
use hermes_instance::IconSource;

use crate::i18n::{I18n, t, ta};
use crate::services::Services;
use crate::services::instances::art_for;
use crate::theme::colors;
use crate::ui::kit::{Tone, activatable, banner, segmented};
use crate::ui::widgets::{ButtonKind, art, button, icon, icon_button, section_label};

/// Built-in icons drawn as glyph art (`builtin/<name>`); a PNG with the same key in the library wins.
pub const BUILTIN_ICONS: [&str; 8] = ["grass", "forest", "stone", "ore", "tnt", "gear", "swords", "castle"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Default,
    Packs,
    Mine,
}

#[derive(Debug, Clone)]
struct Tile {
    key: String,
    label: String,
    source: IconSource,
}

type ApplyFn = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;
type CloseFn = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct IconPickerView {
    subtitle: Option<String>,
    selected: Option<String>,
    pack_icon: Option<String>,
    tab: Tab,
    search: Entity<InputState>,
    tiles: Vec<Tile>,
    error: Option<SharedString>,
    busy: bool,
    on_apply: ApplyFn,
    on_close: CloseFn,
    placeholder: Option<Locale>,
    _subs: Vec<Subscription>,
}

/// Instance icon: the library PNG when it exists, else gradient glyph art.
pub fn icon_art(key: Option<&str>, seed: &str, size: f32, radius: f32, cx: &App) -> AnyElement {
    if let Some(path) = icon_path(key, cx) {
        return img(path).size(px(size)).rounded(px(radius)).object_fit(ObjectFit::Cover).into_any_element();
    }
    art(&art_for(seed, key, None), size, radius).into_any_element()
}

fn icon_path(key: Option<&str>, cx: &App) -> Option<PathBuf> {
    let s = Services::get(cx);
    let key = key?;
    if s.mock || !s.icons.exists(key) {
        return None;
    }
    s.icons.path_for(key).ok()
}

impl IconPickerView {
    pub fn new(
        subtitle: Option<String>,
        current: Option<String>,
        pack_icon: Option<String>,
        on_apply: ApplyFn,
        on_close: CloseFn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![cx.subscribe(&search, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })];
        let mut this = Self {
            subtitle,
            selected: current,
            pack_icon,
            tab: Tab::All,
            search,
            tiles: Vec::new(),
            error: None,
            busy: false,
            on_apply,
            on_close,
            placeholder: None,
            _subs: subs,
        };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let mut tiles: Vec<Tile> = BUILTIN_ICONS
            .iter()
            .map(|n| Tile {
                key: format!("builtin/{n}"),
                label: t(cx, &format!("icon-builtin-{n}")).to_string(),
                source: IconSource::Builtin,
            })
            .collect();
        let services = Services::get(cx);
        if services.mock {
            tiles.extend(mock_tiles());
            self.tiles = tiles;
            return;
        }
        let icons = services.icons.clone();
        let task = crate::rt::spawn_blocking(cx, move || {
            let mut out = Vec::new();
            for src in IconSource::ALL {
                for e in icons.list(src).unwrap_or_default() {
                    let label = e
                        .original_name
                        .clone()
                        .unwrap_or_else(|| e.key.rsplit('/').next().unwrap_or_default().to_owned());
                    out.push(Tile { key: e.key, label, source: src });
                }
            }
            out
        });
        self.tiles = tiles;
        cx.spawn(async move |this, cx| {
            if let Ok(found) = task.await {
                let _ = this.update(cx, |this, cx| {
                    for f in found {
                        if !this.tiles.iter().any(|t| t.key == f.key) {
                            this.tiles.push(f);
                        }
                    }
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
                        this.tab = Tab::Mine;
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

    fn tile_el(&self, i: usize, tile: &Tile, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let active = self.selected.as_deref() == Some(tile.key.as_str());
        let key = tile.key.clone();
        let el = div()
            .id(("icon-tile", i))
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
            .child(icon_art(Some(&tile.key), &tile.key, 56., 12., cx))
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

    fn section(
        &self,
        title_id: &str,
        src: IconSource,
        note: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let c = colors(cx);
        let q = self.search.read(cx).value().to_lowercase();
        let tiles: Vec<(usize, Tile)> = self
            .tiles
            .iter()
            .enumerate()
            .filter(|(_, t)| t.source == src)
            .filter(|(_, t)| q.is_empty() || t.label.to_lowercase().contains(&q) || t.key.contains(&q))
            .map(|(i, t)| (i, t.clone()))
            .collect();
        let count = tiles.len();
        if count == 0 && src != IconSource::Custom {
            return None;
        }
        let els: Vec<AnyElement> = tiles.iter().map(|(i, t)| self.tile_el(*i, t, cx)).collect();
        Some(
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
                .when(count == 0, |d| {
                    d.child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "icon-picker-mine-empty")))
                })
                .into_any_element(),
        )
    }
}

fn mock_tiles() -> Vec<Tile> {
    [
        ("packs/modrinth-cobblemon", "Cobblemon Official", IconSource::Packs),
        ("packs/curseforge-atm10", "All the Mods 10", IconSource::Packs),
        ("packs/modrinth-prominence", "Prominence II", IconSource::Packs),
        ("custom/logo-servidor", "logo-servidor.png", IconSource::Custom),
        ("custom/meu-mundo", "meu-mundo.png", IconSource::Custom),
    ]
    .into_iter()
    .map(|(k, l, s)| Tile { key: k.into(), label: l.into(), source: s })
    .collect()
}

impl Render for IconPickerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        let locale = cx.global::<I18n>().locale();
        if self.placeholder != Some(locale) {
            self.placeholder = Some(locale);
            let p = t(cx, "icon-picker-search");
            self.search.update(cx, |s, cx| s.set_placeholder(p, window, cx));
        }
        let sel = self.selected.clone();
        let preview = |size: f32, radius: f32, cx: &App| {
            icon_art(sel.as_deref(), sel.as_deref().unwrap_or("x"), size, radius, cx)
        };
        let tabs = segmented(
            "icon-picker-tabs",
            [
                (Tab::All, "icon-picker-tab-all"),
                (Tab::Default, "icon-picker-tab-default"),
                (Tab::Packs, "icon-picker-tab-packs"),
                (Tab::Mine, "icon-picker-tab-mine"),
            ]
            .iter()
            .map(|(tab, id)| (t(cx, id), *tab == self.tab, true))
            .collect(),
            false,
            cx,
            |this, i, _, cx| {
                this.tab = [Tab::All, Tab::Default, Tab::Packs, Tab::Mine][i];
                cx.notify();
            },
        );
        let manage = activatable(
            div()
                .id("icon-picker-manage")
                .text_size(px(12.))
                .text_color(c.accent)
                .cursor_pointer()
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .child(t(cx, "icon-picker-manage")),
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
        let packs_note =
            div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "icon-picker-packs-note")).into_any_element();
        let mut sections = Vec::new();
        if matches!(self.tab, Tab::All | Tab::Packs) {
            sections.extend(self.section("icon-picker-section-packs", IconSource::Packs, Some(packs_note), cx));
        }
        if matches!(self.tab, Tab::All | Tab::Default) {
            sections.extend(self.section("icon-picker-section-default", IconSource::Builtin, None, cx));
        }
        if matches!(self.tab, Tab::All | Tab::Mine) {
            sections.extend(self.section("icon-picker-section-mine", IconSource::Custom, Some(manage), cx));
        }
        let error = self.error.clone();
        let on_close = self.on_close.clone();
        let on_close2 = self.on_close.clone();
        let on_close3 = self.on_close.clone();
        let has_pack = self.pack_icon.is_some();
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
                                    .child(t(cx, "icon-picker-title")),
                            )
                            .when_some(self.subtitle.clone(), |d, s| {
                                d.child(div().text_size(px(12.)).text_color(c.muted).child(s))
                            }),
                    )
                    .child(
                        icon_button("icon-picker-close", IconName::X, 30., false, cx)
                            .on_click(move |_, w, cx| on_close(w, cx)),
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
                            .child(preview(128., 26., cx))
                            .child(
                                div()
                                    .flex()
                                    .items_end()
                                    .gap(px(12.))
                                    .child(preview(52., 12., cx))
                                    .child(preview(32., 8., cx))
                                    .child(preview(20., 5., cx)),
                            )
                            .child(
                                div()
                                    .id("icon-picker-drop")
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
                                    .child(div().text_size(px(11.)).text_center().text_color(c.muted).child(ta(
                                        cx,
                                        "icon-picker-formats",
                                        crate::args![("mb", 4_i64), ("size", 256_i64)],
                                    )))
                                    .child(activatable(
                                        button(
                                            "icon-picker-choose",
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
                                    .child(div().w(px(180.)).child(Input::new(&self.search).prefix(icon(
                                        IconName::Search,
                                        14.,
                                        c.muted,
                                    )))),
                            )
                            .child(
                                div()
                                    .id("icon-picker-grid")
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
                    .when(has_pack, |d| {
                        d.child(activatable(
                            button(
                                "icon-picker-restore",
                                ButtonKind::Ghost,
                                Some(IconName::RotateCcw),
                                t(cx, "icon-picker-restore"),
                                true,
                                cx,
                            )
                            .border_1()
                            .border_color(gpui_kit::transparent_black()),
                            cx,
                            |this, _, cx| {
                                this.selected = this.pack_icon.clone();
                                cx.notify();
                            },
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        button("icon-picker-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), false, cx)
                            .tab_index(0)
                            .on_click(move |_, w, cx| on_close2(w, cx)),
                    )
                    .child(activatable(
                        button(
                            "icon-picker-apply",
                            ButtonKind::Primary,
                            Some(IconName::Check),
                            t(cx, "icon-picker-apply"),
                            false,
                            cx,
                        )
                        .border_1()
                        .border_color(gpui_kit::transparent_black()),
                        cx,
                        |this, w, cx| {
                            let key = this.selected.clone();
                            (this.on_apply)(key, w, cx);
                        },
                    )),
            );
        div()
            .id("icon-picker-scrim")
            .absolute()
            .inset_0()
            .bg(c.overlay)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                on_close3(w, cx)
            })
            .child(
                div()
                    .id("icon-picker")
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
