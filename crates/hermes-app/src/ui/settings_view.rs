//! Settings screen (prototype frame 10). The Appearance section is functional: live theme switching,
//! accent color, language, follow-system theme, density and reduced motion.

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowAppearance, div, px,
};
use hermes_core::Locale;
use hermes_theme::{ACCENT_PRESETS, Theme};

use crate::app::{HermesApp, Route, SettingsSection, click};
use crate::i18n::{LanguagePref, t};
use crate::settings::{self, AppSettings};
use crate::theme::{Palette, colors, hsla};
use crate::ui::kit::{dropdown_menu, dropdown_trigger, float};
use crate::ui::widgets::icon;
use crate::ui::widgets::toggle_switch;

/// Localized name of a theme (built-ins are translated, user themes use their own name).
pub fn theme_display_name(id: &str, cx: &App) -> SharedString {
    match id {
        "hermes" | "light" | "dracula" | "onedark" | "darcula" | "classic" => t(cx, &format!("theme-name-{id}")),
        _ => cx
            .global::<AppSettings>()
            .themes
            .get(id)
            .map(|t| SharedString::from(t.name.clone()))
            .unwrap_or_else(|| id.to_string().into()),
    }
}

/// A language's name in that language, as shown in the language list.
fn native_name(locale: Locale) -> &'static str {
    match locale {
        Locale::EnUs => "English",
        Locale::PtBr => "Português",
    }
}

fn section_meta(s: SettingsSection) -> (IconName, &'static str) {
    match s {
        SettingsSection::Appearance => (IconName::Palette, "settings-appearance"),
        SettingsSection::Behavior => (IconName::AppWindow, "settings-behavior"),
        SettingsSection::Java => (IconName::Coffee, "settings-java"),
        SettingsSection::Sandbox => (IconName::Shield, "settings-sandbox"),
        SettingsSection::Downloads => (IconName::HardDrive, "settings-downloads"),
        SettingsSection::Shortcuts => (IconName::Keyboard, "settings-shortcuts"),
        SettingsSection::Experimental => (IconName::FlaskConical, "settings-experimental"),
        SettingsSection::Advanced => (IconName::Wrench, "settings-advanced"),
        SettingsSection::About => (IconName::Info, "settings-about"),
    }
}

impl HermesApp {
    pub fn render_settings(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let nav = SettingsSection::ALL
            .into_iter()
            .map(|s| {
                let (glyph, id) = section_meta(s);
                let active = s == section;
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(c.accent_soft).text_color(c.text).font_weight(FontWeight::MEDIUM))
                    .when(!active, |d| d.text_color(c.muted).hover(move |st| st.bg(c.surface2)))
                    .child(icon(glyph, 16., if active { c.accent } else { c.muted }))
                    .child(t(cx, id))
                    .on_click(click(cx, move |this, _, cx| {
                        this.language_menu = false;
                        this.replace_route(Route::Settings(s), cx)
                    }))
            })
            .collect::<Vec<_>>();
        let body = match section {
            SettingsSection::Appearance => self.render_appearance(window, cx),
            SettingsSection::Behavior => crate::ui::settings_pages::behavior::render(self, window, cx),
            SettingsSection::Java => crate::ui::settings_pages::java::render(self, window, cx),
            SettingsSection::Sandbox => crate::ui::settings_pages::sandbox::render(self, window, cx),
            SettingsSection::Downloads => crate::ui::settings_pages::downloads::render(self, window, cx),
            SettingsSection::Shortcuts => crate::ui::settings_pages::shortcuts::render(self, window, cx),
            SettingsSection::Experimental => crate::ui::settings_pages::experimental::render(self, window, cx),
            SettingsSection::Advanced => crate::ui::settings_pages::advanced::render(self, window, cx),
            SettingsSection::About => crate::ui::settings_pages::about::render(self, window, cx),
        };
        // The section menu stays put (full height, its own scroll only if it overflows); only the
        // page body scrolls, with its own scrollbar and its own offset per section.
        let (_, section_id) = section_meta(section);
        div()
            .flex()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(250.))
                    .h_full()
                    .gap(px(2.))
                    .px(px(20.))
                    .py(px(20.))
                    .border_r_1()
                    .border_color(c.border)
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .px(px(10.))
                            .pb(px(10.))
                            .child(t(cx, "nav-settings")),
                    )
                    .children(nav)
                    .overflow_y_scrollbar()
                    .id("settings-nav"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(div().id("settings-body").px(px(32.)).py(px(24.)).child(body).on_click(click(
                        cx,
                        |this, _, cx| {
                            if std::mem::take(&mut this.language_menu) {
                                cx.notify();
                            }
                        },
                    )))
                    .overflow_y_scrollbar()
                    .id(SharedString::from(format!("{section_id}-scroll"))),
            )
            .into_any_element()
    }

    fn render_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let s = cx.global::<AppSettings>();
        let active_id = s.config.appearance.theme.clone();
        let accent = s.accent();
        let follow = s.follow_system;
        let reduce = s.config.appearance.reduce_motion;
        let lang = s.language();
        let themes: Vec<Theme> = s.themes.all().cloned().collect();
        let issues: Vec<(String, usize)> = s
            .themes
            .user()
            .iter()
            .filter(|l| !l.contrast.is_empty())
            .map(|l| (l.theme.id.clone(), l.contrast.len()))
            .collect();

        let cards: Vec<AnyElement> = themes
            .iter()
            .map(|th| {
                let active = th.id == active_id;
                let id = th.id.clone();
                let name = theme_display_name(&th.id, cx);
                let warn = issues.iter().any(|(i, _)| *i == th.id);
                div()
                    .id(SharedString::from(format!("theme-card-{}", th.id)))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .h(px(152.))
                    .p(px(8.))
                    .rounded(px(12.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(if active { c.accent } else { c.border })
                    .cursor_pointer()
                    .when(!active, |d| d.hover(move |st| st.border_color(c.border_strong)))
                    .child(theme_preview(th))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(4.))
                            .child(radio(active, &c))
                            .child(div().flex_1().truncate().font_weight(FontWeight::MEDIUM).child(name))
                            .when(warn, |d| d.child(icon(IconName::TriangleAlert, 14., c.warning))),
                    )
                    .on_click(click(cx, move |this, _, cx| {
                        cx.global_mut::<AppSettings>().follow_system = false;
                        settings::set_theme(&id, cx);
                        this.notify_settings(cx);
                    }))
                    .into_any_element()
            })
            .collect();

        let swatches = ACCENT_PRESETS
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let p = *p;
                let selected = accent == Some(p) || (accent.is_none() && i == 0 && active_id == "hermes");
                div()
                    .id(("accent", i))
                    .size(px(22.))
                    .rounded(px(11.))
                    .bg(hsla(p))
                    .cursor_pointer()
                    .when(selected, |d| d.border_2().border_color(c.text))
                    .on_click(click(cx, move |this, _, cx| {
                        settings::set_accent(Some(p), cx);
                        this.notify_settings(cx);
                    }))
            })
            .collect::<Vec<_>>();

        // System first, then every supported language, named in itself.
        let languages: Vec<LanguagePref> =
            std::iter::once(LanguagePref::System).chain(Locale::ALL.into_iter().map(LanguagePref::Fixed)).collect();
        let labels: Vec<SharedString> = languages
            .iter()
            .map(|p| match p {
                LanguagePref::System => t(cx, "language-system"),
                LanguagePref::Fixed(locale) => native_name(*locale).into(),
            })
            .collect();
        let selected = languages.iter().position(|p| *p == lang).unwrap_or(0);
        let open = self.language_menu;
        let trigger = dropdown_trigger("language", None, labels[selected].clone(), open, cx, |this, _, cx| {
            this.language_menu = !this.language_menu;
            cx.notify();
        });
        let language_select = div()
            .relative()
            .flex_none()
            .w(px(220.))
            .child(trigger)
            .when(open, |d| {
                let items = labels.iter().enumerate().map(|(i, l)| (l.clone(), i == selected)).collect();
                d.child(float(dropdown_menu("language-items", items, cx, move |this, i, _, cx| {
                    this.language_menu = false;
                    if let Some(pref) = languages.get(i) {
                        settings::set_language(*pref, cx);
                    }
                    this.notify_settings(cx);
                })))
            })
            .into_any_element();
        let density = segmented(
            "density",
            vec![
                (t(cx, "appearance-density-compact"), self.compact_density),
                (t(cx, "appearance-density-comfortable"), !self.compact_density),
            ],
            cx,
            |this, i, cx| {
                this.compact_density = i == 0;
                cx.notify();
            },
        );
        let system_dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);

        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().text_size(px(22.)).font_weight(FontWeight::BOLD).child(t(cx, "settings-appearance")))
            .child(div().text_color(c.muted).pb(px(14.)).child(t(cx, "appearance-subtitle")))
            .child(div().grid().grid_cols(3).gap(px(12.)).children(cards))
            .child(div().h(px(18.)))
            .child(setting_row(
                t(cx, "appearance-accent"),
                t(cx, "appearance-accent-desc"),
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(swatches)
                    .child(
                        div()
                            .id("accent-reset")
                            .ml(px(6.))
                            .text_size(px(12.))
                            .text_color(c.accent)
                            .cursor_pointer()
                            .child(t(cx, "appearance-accent-reset"))
                            .on_click(click(cx, |this, _, cx| {
                                settings::set_accent(None, cx);
                                this.notify_settings(cx);
                            })),
                    )
                    .into_any_element(),
                &c,
            ))
            .child(setting_row(t(cx, "appearance-language"), t(cx, "appearance-language-desc"), language_select, &c))
            .child(setting_row(
                t(cx, "appearance-follow-system"),
                t(cx, "appearance-follow-system-desc"),
                toggle_switch("follow-system")
                    .checked(follow)
                    .on_click({
                        let entity = cx.entity();
                        move |on, _, cx| {
                            let on = *on;
                            cx.global_mut::<AppSettings>().follow_system = on;
                            if on {
                                settings::set_theme(if system_dark { "hermes" } else { "light" }, cx);
                            }
                            entity.update(cx, |_, cx| cx.notify());
                        }
                    })
                    .into_any_element(),
                &c,
            ))
            .child(setting_row(t(cx, "appearance-density"), t(cx, "appearance-density-desc"), density, &c))
            .child(setting_row(
                t(cx, "appearance-reduce-motion"),
                t(cx, "appearance-reduce-motion-desc"),
                toggle_switch("reduce-motion")
                    .checked(reduce)
                    .on_click(|on, _, cx| settings::set_reduce_motion(*on, cx))
                    .into_any_element(),
                &c,
            ))
            .into_any_element()
    }

    fn notify_settings(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }
}

pub fn radio(active: bool, c: &Palette) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(8.))
        .border_1()
        .border_color(if active { c.accent } else { c.border_strong })
        .when(active, |d| d.child(div().size(px(6.)).rounded(px(3.)).bg(c.accent)))
}

pub fn setting_row(title: SharedString, desc: SharedString, control: AnyElement, c: &Palette) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .py(px(12.))
        .border_b_1()
        .border_color(c.border)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(2.))
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().text_size(px(12.)).text_color(c.muted).child(desc)),
        )
        .child(control)
}

pub fn segmented(
    id: &'static str,
    options: Vec<(SharedString, bool)>,
    cx: &mut Context<HermesApp>,
    on_select: impl Fn(&mut HermesApp, usize, &mut Context<HermesApp>) + 'static,
) -> AnyElement {
    let c = colors(cx);
    let on_select = std::rc::Rc::new(on_select);
    div()
        .flex()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(8.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .children(options.into_iter().enumerate().map(|(i, (label, active))| {
            let f = on_select.clone();
            div()
                .id((id, i))
                .h(px(28.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .cursor_pointer()
                .when(active, |d| d.bg(c.surface3).font_weight(FontWeight::SEMIBOLD).text_color(c.text))
                .when(!active, |d| d.text_color(c.muted).hover(move |st| st.text_color(c.text)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| f(this, i, cx)))
        }))
        .into_any_element()
}

/// Miniature of a theme drawn with its own tokens (not the active theme's).
fn theme_preview(th: &Theme) -> gpui_kit::Div {
    let p = Palette::from_theme(th);
    let mini_card = |dot: Hsla| {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .flex_1()
            .h(px(42.))
            .p(px(6.))
            .rounded(px(4.))
            .bg(p.surface)
            .border_1()
            .border_color(p.border)
            .child(div().size(px(12.)).rounded(px(3.)).bg(dot))
            .child(div().h(px(3.)).w_full().rounded(px(2.)).bg(p.muted))
    };
    div()
        .flex()
        .h(px(108.))
        .rounded(px(6.))
        .overflow_hidden()
        .bg(p.bg)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .w(px(22.))
                .p(px(5.))
                .bg(p.rail)
                .child(div().size(px(11.)).rounded(px(3.)).bg(p.accent))
                .child(div().h(px(3.)).w(px(10.)).mt(px(4.)).rounded(px(2.)).bg(p.subtle))
                .child(div().h(px(3.)).w(px(10.)).rounded(px(2.)).bg(p.subtle)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(8.))
                .p(px(8.))
                .child(div().h(px(4.)).w(px(56.)).rounded(px(2.)).bg(p.text))
                .child(div().flex().gap(px(6.)).child(mini_card(p.warning)).child(mini_card(p.success)))
                .child(div().flex().justify_end().child(div().h(px(11.)).w(px(36.)).rounded(px(3.)).bg(p.accent))),
        )
}
