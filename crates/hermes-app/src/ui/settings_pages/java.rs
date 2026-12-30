//! Settings → Java and memory (global defaults): detected Java installations (`hermes-java`
//! discovery, cached in `<data>/java/detected.json`), Hermes-managed runtimes, default memory and
//! downloads by distribution, garbage collector, extra JVM arguments.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled,
    Subscription, Window, div, px,
};
use hermes_core::instance::GcPreset;
use hermes_core::{Locale, Localize as _};
use hermes_java::{DiscoverOptions, JavaInstall, JavaSource, RuntimeMeta};

use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::java::{self as java_svc, DISTRIBUTIONS};
use crate::services::{AppModels, Services};
use crate::theme::colors;
use crate::ui::kit::{
    Tone, activatable, banner, mono, page_title, pill, radio_card, section, segmented, setting_row, stepper,
};
use crate::ui::new_instance_view::Load;
use crate::ui::widgets::{ButtonKind, button, icon};

pub struct JavaPageState {
    installs: Load<Vec<JavaInstall>>,
    managed: Vec<(std::path::PathBuf, RuntimeMeta)>,
    ram_mb: Option<u64>,
    args: Entity<InputState>,
    args_locale: Option<Locale>,
    /// Distribution (index in [`DISTRIBUTIONS`]) and major picked for download.
    download: (usize, u32),
    /// [`java_svc::installs_epoch`] of the last detection.
    epoch: u64,
    _subs: Vec<Subscription>,
}

impl JavaPageState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let args = cx.new(|cx| InputState::new(window, cx));
        let current = cx.global::<crate::settings::AppSettings>().config.java.extra_jvm_args.join(" ");
        args.update(cx, |s, cx| s.set_value(current, window, cx));
        let subs = vec![cx.subscribe(&args, |_, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let v: Vec<String> = input.read(cx).value().split_whitespace().map(str::to_owned).collect();
                AppModels::get(cx).settings.update(cx, |s, cx| s.edit(cx, |c| c.java.extra_jvm_args = v));
            }
        })];
        let mut this = Self {
            installs: Load::Idle,
            managed: Vec::new(),
            ram_mb: hermes_java::system_ram_mb(),
            args,
            args_locale: None,
            download: (0, 21),
            epoch: java_svc::installs_epoch(),
            _subs: subs,
        };
        this.detect(cx);
        this
    }

    fn detect(&mut self, cx: &mut Context<Self>) {
        let s = Services::get(cx);
        if s.mock {
            self.installs = Load::Ready(mock_installs());
            return;
        }
        self.installs = Load::Loading;
        let java_dir = s.dirs.java();
        let opts = DiscoverOptions::from_env(java_dir.clone());
        let cache = java_dir.join("detected.json");
        let task = crate::rt::spawn(cx, async move {
            let installs = hermes_java::detect_installs(&opts, &cache).await;
            let managed =
                tokio::task::spawn_blocking(move || hermes_java::list_managed(&java_dir)).await.unwrap_or_default();
            (installs, managed)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok((i, m)) => {
                        this.installs = Load::Ready(i);
                        this.managed = m;
                    }
                    Err(e) => this.installs = Load::Failed(e.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn mock_installs() -> Vec<JavaInstall> {
    let mk = |v: &str, major: u32, vendor: &str, path: &str, source: JavaSource| JavaInstall {
        path: path.into(),
        home: path.into(),
        major,
        version: v.into(),
        vendor: vendor.into(),
        arch: hermes_java::Arch::X64,
        vm: hermes_java::VmKind::HotSpot,
        source,
        other_sources: Vec::new(),
    };
    vec![
        mk("21.0.5", 21, "Eclipse Adoptium", "C:\\...\\HermesClient\\java\\temurin-21", JavaSource::Managed),
        mk("17.0.13", 17, "Azul Systems, Inc.", "C:\\Program Files\\Zulu\\zulu-17", JavaSource::Registry),
        mk("21.0.4", 21, "Microsoft", "C:\\Program Files\\Microsoft\\jdk-21.0.4", JavaSource::Path),
    ]
}

fn gc_meta(g: GcPreset) -> (&'static str, &'static str) {
    match g {
        GcPreset::G1 => ("settings-java-gc-g1", "settings-java-gc-g1-desc"),
        GcPreset::ZgcGenerational => ("settings-java-gc-zgc", "settings-java-gc-zgc-desc"),
        GcPreset::Shenandoah => ("settings-java-gc-shenandoah", "settings-java-gc-shenandoah-desc"),
        GcPreset::Custom => ("settings-java-gc-custom", "settings-java-gc-custom-desc"),
    }
}

fn mem_label(mb: u32, cx: &App) -> SharedString {
    if mb >= 1024 && mb.is_multiple_of(512) {
        format!("{} GB", cx.global::<I18n>().number(f64::from(mb) / 1024., 1)).into()
    } else {
        format!("{mb} MB").into()
    }
}

pub fn render(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let state = app.screen::<JavaPageState>(cx, |cx| cx.new(|cx| JavaPageState::new(window, cx)));
    {
        let locale = cx.global::<I18n>().locale();
        let p = t(cx, "settings-java-args-placeholder");
        state.update(cx, |s, cx| {
            if s.epoch != java_svc::installs_epoch() {
                s.epoch = java_svc::installs_epoch();
                s.detect(cx);
            }
            if s.args_locale != Some(locale) {
                s.args_locale = Some(locale);
                s.args.update(cx, |i, cx| i.set_placeholder(p, window, cx));
            }
        });
    }
    let c = colors(cx);
    let cfg = cx.global::<crate::settings::AppSettings>().config.java.clone();
    let st = state.read(cx);
    let ram = st.ram_mb;
    let args_input = st.args.clone();
    let managed = st.managed.clone();
    let installs: Load<Vec<JavaInstall>> = st.installs.clone();
    let (dist_index, major) = st.download;

    let list: AnyElement = match &installs {
        Load::Ready(list) if list.is_empty() => {
            banner(Tone::Warning, t(cx, "settings-java-none"), None, &c).into_any_element()
        }
        Load::Ready(list) => {
            let i18n = cx.global::<I18n>();
            let rows: Vec<AnyElement> = list
                .iter()
                .map(|j| {
                    let src = j.sources().map(|s| i18n.message(&s.message())).collect::<Vec<_>>().join(", ");
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(14.))
                        .py(px(10.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(c.border)
                        .bg(c.bg)
                        .child(icon(IconName::Coffee, 16., c.muted))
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
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(format!("Java {} ({})", j.major, j.version)),
                                        )
                                        .when(j.source == JavaSource::Managed, |d| {
                                            d.child(pill(t(cx, "settings-java-managed-tag"), c.success, c.success_soft))
                                        }),
                                )
                                .child(div().text_size(px(12.)).text_color(c.muted).child(format!(
                                    "{} · {} · {}",
                                    j.arch.slug(),
                                    j.vendor,
                                    src
                                ))),
                        )
                        .child(
                            div()
                                .max_w(px(320.))
                                .truncate()
                                .text_color(c.subtle)
                                .child(mono(j.home.display().to_string(), cx)),
                        )
                        .into_any_element()
                })
                .collect();
            div().flex().flex_col().gap(px(8.)).children(rows).into_any_element()
        }
        Load::Failed(m) => banner(Tone::Danger, m.clone(), None, &c).into_any_element(),
        _ => div().text_color(c.muted).child(t(cx, "settings-java-detecting")).into_any_element(),
    };
    let count = installs.ready().map(|l| l.len()).unwrap_or(0);
    let detect_btn = {
        let s = state.clone();
        activatable(
            button(
                "java-detect",
                ButtonKind::Secondary,
                Some(IconName::ScanSearch),
                t(cx, "settings-java-detect"),
                true,
                cx,
            ),
            cx,
            move |_, _, cx| {
                s.update(cx, |s, cx| s.detect(cx));
            },
        )
    };
    let managed_rows: Vec<AnyElement> = managed
        .iter()
        .map(|(dir, m)| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(6.))
                .child(icon(IconName::Package, 14., c.muted))
                .child(div().font_weight(FontWeight::MEDIUM).child(format!("Java {} · {}", m.major, m.version_name)))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(java_svc::distribution_name(m.provider).unwrap_or(m.provider.slug())),
                )
                .child(div().flex_1())
                .child(div().max_w(px(300.)).truncate().text_color(c.subtle).child(mono(dir.display().to_string(), cx)))
                .into_any_element()
        })
        .collect();

    let (rec_min, rec_max) = hermes_java::recommend_memory(ram.unwrap_or(0), 0);
    let issues = hermes_java::validate_memory(cfg.min_memory_mb, cfg.max_memory_mb, ram, false);
    let i18n = cx.global::<I18n>();
    let issue_msgs: Vec<SharedString> = issues.iter().map(|i| SharedString::from(i18n.message(&i.message()))).collect();
    let min_step = stepper("java-min", mem_label(cfg.min_memory_mb, cx), cx, |_, d, _, cx| {
        AppModels::get(cx).settings.update(cx, |s, cx| {
            s.edit(cx, |c| {
                let v = (c.java.min_memory_mb as i64 + d as i64 * 512).clamp(256, c.java.max_memory_mb as i64);
                c.java.min_memory_mb = v as u32;
            })
        });
    });
    let max_step = stepper("java-max", mem_label(cfg.max_memory_mb, cx), cx, move |_, d, _, cx| {
        AppModels::get(cx).settings.update(cx, |s, cx| {
            s.edit(cx, |c| {
                let cap = ram.map(|r| r as i64).unwrap_or(65536).max(1024);
                let v = (c.java.max_memory_mb as i64 + d as i64 * 512).clamp(512, cap);
                c.java.max_memory_mb = v as u32;
                c.java.min_memory_mb = c.java.min_memory_mb.min(c.java.max_memory_mb);
            })
        });
    });
    let apply_rec = activatable(
        button(
            "java-apply-rec",
            ButtonKind::Ghost,
            Some(IconName::Sparkles),
            t(cx, "settings-java-apply-recommended"),
            true,
            cx,
        )
        .border_1()
        .border_color(gpui_kit::transparent_black()),
        cx,
        move |_, _, cx| {
            AppModels::get(cx).settings.update(cx, |s, cx| {
                s.edit(cx, |c| {
                    c.java.min_memory_mb = rec_min;
                    c.java.max_memory_mb = rec_max;
                })
            });
        },
    );
    let gcs = [GcPreset::G1, GcPreset::ZgcGenerational, GcPreset::Shenandoah, GcPreset::Custom];
    let gc_cards: Vec<AnyElement> = gcs
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let (title, desc) = gc_meta(*g);
            let g = *g;
            radio_card(("java-gc", i), None, t(cx, title), t(cx, desc), cfg.gc == g, 74., cx, move |_, _, cx| {
                AppModels::get(cx).settings.update(cx, |s, cx| s.edit(cx, |c| c.java.gc = g));
            })
            .into_any_element()
        })
        .collect();
    let ram_text: SharedString = match ram {
        Some(r) => ta(
            cx,
            "settings-java-ram",
            crate::args![("ram", format!("{} GB", cx.global::<I18n>().number(r as f64 / 1024., 1)))],
        ),
        None => t(cx, "settings-java-ram-unknown"),
    };

    // --- Download a runtime
    let dist = DISTRIBUTIONS[dist_index];
    let installed = managed.iter().any(|(_, m)| m.provider == dist.provider && m.major == major);
    let busy = java_svc::download_active(cx);
    let dist_picker = {
        let s = state.clone();
        segmented(
            "java-dl-dist",
            DISTRIBUTIONS.iter().enumerate().map(|(i, d)| (d.name.into(), i == dist_index, true)).collect(),
            false,
            cx,
            move |_, i, _, cx| {
                s.update(cx, |s, cx| {
                    s.download.0 = i;
                    // A major the new distribution does not offer falls back to the current LTS.
                    if !DISTRIBUTIONS[i].majors.contains(&s.download.1) {
                        s.download.1 = 21;
                    }
                    cx.notify();
                });
            },
        )
    };
    let major_picker = {
        let s = state.clone();
        segmented(
            "java-dl-major",
            dist.majors.iter().map(|m| (format!("Java {m}").into(), *m == major, true)).collect(),
            false,
            cx,
            move |_, i, _, cx| {
                s.update(cx, |s, cx| {
                    s.download.1 = dist.majors[i];
                    cx.notify();
                });
            },
        )
    };
    let download_label = match (busy, installed) {
        (true, _) => "settings-java-downloading",
        (false, true) => "settings-java-download-again",
        (false, false) => "settings-java-download-button",
    };
    let download_btn =
        button("java-download", ButtonKind::Primary, Some(IconName::Download), t(cx, download_label), !busy, cx);
    let download_btn = if busy {
        download_btn
    } else {
        activatable(download_btn, cx, move |_, _, cx| java_svc::download(dist, major, cx))
    };
    let dist_desc = match dist.provider {
        hermes_java::RuntimeProvider::Adoptium => "settings-java-dist-temurin",
        hermes_java::RuntimeProvider::Azul => "settings-java-dist-zulu",
        _ => "settings-java-dist-mojang",
    };
    let download_section = section(t(cx, "settings-java-download"), Some(t(cx, "settings-java-download-desc")), &c)
        .child(div().flex().flex_wrap().child(dist_picker))
        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, dist_desc)))
        .child(div().flex().flex_wrap().items_center().gap(px(10.)).child(major_picker).child(download_btn))
        .when(installed && !busy, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(icon(IconName::CircleCheck, 14., c.success))
                    .child(t(cx, "settings-java-download-installed")),
            )
        });

    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(page_title(t(cx, "settings-java"), Some(t(cx, "settings-java-subtitle")), &c))
        .child(
            section(
                t(cx, "settings-java-installs"),
                Some(ta(cx, "settings-java-installs-desc", crate::args![("count", count as i64)])),
                &c,
            )
            .child(list)
            .child(div().flex().gap(px(8.)).child(detect_btn)),
        )
        .when(!managed_rows.is_empty(), |d| {
            d.child(
                section(t(cx, "settings-java-managed"), Some(t(cx, "settings-java-managed-desc")), &c)
                    .children(managed_rows),
            )
        })
        .child(download_section)
        .child(
            section(t(cx, "settings-java-memory"), Some(ram_text), &c)
                .child(setting_row(t(cx, "settings-java-min"), Some(t(cx, "settings-java-min-desc")), min_step, &c))
                .child(setting_row(t(cx, "settings-java-max"), Some(t(cx, "settings-java-max-desc")), max_step, &c))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(icon(IconName::Sparkles, 14., c.success))
                        .child(div().flex_1().child(ta(
                            cx,
                            "settings-java-recommended",
                            crate::args![
                                ("min", mem_label(rec_min, cx).to_string()),
                                ("max", mem_label(rec_max, cx).to_string())
                            ],
                        )))
                        .child(apply_rec),
                )
                .children(issue_msgs.into_iter().map(|m| banner(Tone::Warning, m, None, &c))),
        )
        .child(
            section(t(cx, "settings-java-gc"), Some(t(cx, "settings-java-gc-desc")), &c)
                .child(div().flex().gap(px(10.)).children(gc_cards)),
        )
        .child(
            section(t(cx, "settings-java-args"), Some(t(cx, "settings-java-args-desc")), &c)
                .child(Input::new(&args_input)),
        )
        .into_any_element()
}
