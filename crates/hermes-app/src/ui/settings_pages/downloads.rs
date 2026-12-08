//! Settings → Downloads and storage: parallel downloads, data folders (shown, openable), cache size
//! and "Clear cache".

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, px,
};

use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::{AppModels, Services};
use crate::theme::colors;
use crate::ui::kit::{activatable, format_bytes, mono, page_title, section, setting_row, stepper};
use crate::ui::widgets::{ButtonKind, button};

/// Cache size (`None` while measuring).
pub struct StorageState {
    cache_bytes: Option<u64>,
    clearing: bool,
}

fn dir_size(dir: &Path, depth: u32) -> u64 {
    if depth > 16 {
        return 0;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(ft) if ft.is_dir() => dir_size(&e.path(), depth + 1),
            Ok(ft) if ft.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

fn clear_dir(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let r = match e.file_type() {
            Ok(ft) if ft.is_dir() => std::fs::remove_dir_all(&p),
            Ok(_) => std::fs::remove_file(&p),
            Err(e) => Err(e),
        };
        if let Err(err) = r {
            tracing::warn!("could not remove {}: {err}", p.display());
        }
    }
}

impl StorageState {
    fn measure(&mut self, cache: PathBuf, cx: &mut Context<Self>) {
        self.cache_bytes = None;
        let task = crate::rt::spawn_blocking(cx, move || dir_size(&cache, 0));
        cx.spawn(async move |this, cx| {
            let n = task.await.unwrap_or(0);
            let _ = this.update(cx, |s, cx| {
                s.cache_bytes = Some(n);
                s.clearing = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn clear(&mut self, cache: PathBuf, cx: &mut Context<Self>) {
        self.clearing = true;
        let c2 = cache.clone();
        let task = crate::rt::spawn_blocking(cx, move || clear_dir(&c2));
        cx.spawn(async move |this, cx| {
            let _ = task.await;
            let _ = this.update(cx, |s, cx| s.measure(cache, cx));
        })
        .detach();
        cx.notify();
    }
}

pub fn render(app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let services = Services::get(cx);
    let mock = services.mock;
    let dirs = services.dirs.clone();
    let custom_root = services.custom_root;
    let cache = dirs.cache.clone();
    let state = app.screen::<StorageState>(cx, |cx| {
        cx.new(|cx| {
            let mut s = StorageState { cache_bytes: None, clearing: false };
            if mock {
                s.cache_bytes = Some(412 * 1024 * 1024);
            } else {
                s.measure(cache.clone(), cx);
            }
            s
        })
    });
    let cfg = cx.global::<crate::settings::AppSettings>().config.downloads.clone();
    let parallel = stepper("dl-parallel", cfg.max_parallel.to_string().into(), cx, |_, d, _, cx| {
        AppModels::get(cx).settings.update(cx, |s, cx| {
            s.edit(cx, |c| {
                c.downloads.max_parallel = (c.downloads.max_parallel as i64 + d as i64 * 2).clamp(1, 64) as usize;
                c.downloads.max_per_host = c.downloads.max_per_host.min(c.downloads.max_parallel);
            })
        });
    });
    let per_host = stepper("dl-per-host", cfg.max_per_host.to_string().into(), cx, |_, d, _, cx| {
        AppModels::get(cx).settings.update(cx, |s, cx| {
            s.edit(cx, |c| {
                c.downloads.max_per_host =
                    (c.downloads.max_per_host as i64 + d as i64).clamp(1, c.downloads.max_parallel as i64) as usize
            })
        });
    });
    let folder_row = |id: &'static str, title: SharedString, path: PathBuf, cx: &mut Context<HermesApp>| {
        let p2 = path.clone();
        let open = activatable(
            button(id, ButtonKind::Secondary, Some(IconName::FolderOpen), t(cx, "settings-downloads-open"), true, cx),
            cx,
            move |_, _, cx| {
                if !Services::get(cx).mock {
                    let _ = std::fs::create_dir_all(&p2);
                    cx.open_with_system(&p2);
                }
            },
        );
        setting_row(
            title,
            None,
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().max_w(px(360.)).truncate().text_color(c.muted).child(mono(path.display().to_string(), cx)))
                .child(open),
            &c,
        )
    };
    let (bytes, clearing) = {
        let s = state.read(cx);
        (s.cache_bytes, s.clearing)
    };
    let size: SharedString = match bytes {
        Some(b) => format_bytes(b, cx).into(),
        None => t(cx, "settings-downloads-measuring"),
    };
    let st = state.clone();
    let clear = activatable(
        button(
            "dl-clear-cache",
            ButtonKind::Secondary,
            Some(IconName::Eraser),
            if clearing { t(cx, "settings-downloads-clearing") } else { t(cx, "settings-downloads-clear") },
            true,
            cx,
        ),
        cx,
        move |_, _, cx| {
            if Services::get(cx).mock {
                return;
            }
            let cache = Services::get(cx).dirs.cache.clone();
            st.update(cx, |s, cx| s.clear(cache, cx));
        },
    );
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(page_title(t(cx, "settings-downloads"), Some(t(cx, "settings-downloads-subtitle")), &c))
        .child(
            section(t(cx, "settings-downloads-network"), None, &c)
                .child(setting_row(
                    t(cx, "settings-downloads-parallel"),
                    Some(t(cx, "settings-downloads-parallel-desc")),
                    parallel,
                    &c,
                ))
                .child(setting_row(
                    t(cx, "settings-downloads-per-host"),
                    Some(t(cx, "settings-downloads-per-host-desc")),
                    per_host,
                    &c,
                )),
        )
        .child(
            section(
                t(cx, "settings-downloads-folders"),
                Some(if custom_root {
                    t(cx, "settings-downloads-custom-root")
                } else {
                    t(cx, "settings-downloads-folders-desc")
                }),
                &c,
            )
            .child(folder_row("dl-open-data", t(cx, "settings-downloads-data"), dirs.root.clone(), cx))
            .child(folder_row("dl-open-config", t(cx, "settings-downloads-config"), dirs.config.clone(), cx))
            .child(folder_row(
                "dl-open-cache",
                t(cx, "settings-downloads-cache-dir"),
                dirs.cache.clone(),
                cx,
            )),
        )
        .child(section(t(cx, "settings-downloads-cache"), Some(t(cx, "settings-downloads-cache-desc")), &c).child(
            setting_row(
                ta(cx, "settings-downloads-cache-size", crate::args![("size", size.to_string())]),
                None,
                clear,
                &c,
            ),
        ))
        .when(mock, |d| d.child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "settings-mock-note"))))
        .into_any_element()
}
