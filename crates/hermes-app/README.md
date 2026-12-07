# hermes-app

The Hermes Client binary (`hermes`): the GPUI user interface. Phase 1 renders the prototype screens with
mock data; the domain crates plug in later.

## Running

```powershell
$env:CARGO_TARGET_DIR = "target-app"
cargo +1.100.1 run -p hermes-app            # the window opens at 1280×800 (minimum 1024×640)
cargo +1.100.1 test -p hermes-app --lib --tests
cargo +1.100.1 clippy -p hermes-app -p hermes-theme --all-targets -- -D warnings
```

`RUST_LOG=debug` shows missing translations and other diagnostics.

## UI stack: GPUI Kit 0.13 (gpui-component 0.13 + gpui-pre 0.3.16)

We depend on **`gpui-kit = "=0.13.0"`** only. It is the facade of the Longbridge GPUI Kit (Apache-2.0) and
pulls in, with matching versions:

| Layer | Crate (package) | Version |
|---|---|---|
| GPUI | `gpui-pre` (renamed `gpui`) | `=0.3.16` (snapshot of `zed@344bcda`) |
| Platform | `gpui-pre-platform` | `=0.3.16` |
| Base | `gpui-base` | `0.13.0` |
| Components | `gpui-component` | `0.13.0` |
| Icons | `gpui-kit-assets` (Lucide, ISC/MIT) | `0.13.0` |

Why:

- `gpui` on crates.io (0.2.x) is stale and Zed's `main` moves fast. `gpui-component` 0.13 pins
  `gpui-pre =0.3.16`, a published, versioned GPUI snapshot, so we never follow a floating git revision and never
  fight version conflicts between GPUI and the component library (`docs/01-arquitetura.md` §3.1).
- `gpui-kit` re-exports GPUI (`gpui_kit::*`), the platform (`gpui_kit::application()`), the components
  (`gpui_kit::component`) and the icon assets (`gpui_kit::assets`), so the app lists a single UI dependency.
- It builds and runs on Windows (verified on Windows 11: rendering, custom title bar, text input, tooltips).

**Toolchain:** `gpui-pre-macros 0.3.16` uses `str::trim_prefix`, stabilized in **Rust 1.100**. The crate declares
`rust-version = "1.100"`; with an older default toolchain use `cargo +1.100.1 ...`. The other crates of the
workspace keep building on 1.99.

`lib.rs` contains `extern crate gpui_kit as gpui;` because GPUI's derive macros (`actions!`, `IntoElement`)
emit `gpui::` paths — this is the alias GPUI Kit documents.

## Layout

| Module | Role |
|---|---|
| `lib.rs` / `main.rs` | Bootstrap: tokio runtime, fonts, gpui-component init, settings, i18n, theme, key bindings, window |
| `rt` | tokio ⇄ GPUI bridge (own implementation of the `gpui_tokio` idea, §4): `Tokio` global, `rt::spawn` / `rt::spawn_blocking` return a `gpui::Task`; dropping it aborts the tokio task |
| `theme` | Maps `hermes_theme::Theme` tokens to a `Palette` of GPUI colors (`ActiveTheme` global) and to gpui-component's `Theme` |
| `settings` | `AppSettings` global: `hermes_store::GlobalConfig` (`config.toml`), theme registry (built-in + `<data>/themes/*.toml`), save on change (tokio blocking pool) |
| `i18n` | Fluent bundles, locale negotiation, locale-aware number formatting |
| `assets` | Asset source (full Lucide catalog) and embedded fonts |
| `model` | View models rendered by the screens |
| `mock` | **Mock data, isolated** — the only place to replace when wiring the domain crates |
| `app` | Root view `HermesApp`: routes, history (Alt ←/→), overlays, actions and key bindings |
| `ui::shell` | Rail, top bar (breadcrumb, Ctrl K search, running pill, tasks), command palette, tasks popover, new-instance modal |
| `ui::window_controls` | Custom title bar: drag region and caption buttons |
| `ui::library` | Library: collapsible groups, loader filters, text filter, fixed 126 px cards, play-time badges, states |
| `ui::instance` | Instance header (play-time stats, Play, pencil on the icon), tabs, Content tab (mods table, toggles, selection, batch bar) |
| `ui::settings_view` | Settings: Appearance (6 themes live, accent, language, follow system, density, reduce motion) |
| `ui::widgets` | Buttons, chips, tags, keycaps, art, progress bar, "under construction" placeholder |

## Internationalization

- UI strings live in `locales/en-US/app.ftl` and `locales/pt-BR/app.ftl` (Project Fluent, kebab-case ids).
  `en-US` is the default and the fallback; a missing id renders as the id itself and is logged at debug level.
- **Aggregation:** `build.rs` scans `crates/*/locales/<locale>/*.ftl` and generates `FTL_RESOURCES` with one
  `include_str!` per file, so the binary embeds the strings of every crate. Domain crates return
  `hermes_core::Message` values, resolved by `I18n::message`. A crate that adds a `locales/` folder for the first
  time needs a rebuild trigger (e.g. touch `build.rs`); later edits are tracked.
- **Locale:** `GlobalConfig::language` (`None` = follow the OS, read with `sys-locale` and negotiated by
  `Locale::negotiate`). Settings → Appearance → Language switches live and persists.
- **Numbers:** a custom Fluent formatter groups numbers per locale (`10,532 h` in en-US, `10.532 h` in pt-BR);
  `I18n::number` does the same in Rust code.
- Test `every_id_exists_in_both_locales` checks that both locales define exactly the same ids (all crates).

## Custom title bar

The OS caption is removed (`TitlebarOptions::appears_transparent`, `WindowDecorations::Client` on Linux) and the
top bar doubles as the title bar:

- **Windows:** regions are tagged with `window_control_area(Drag | Min | Max | Close)`; GPUI answers
  `WM_NCHITTEST` accordingly, so dragging, double-click to maximize, Aero snap and the Windows 11 snap-layouts
  flyout on the maximize button are native. Interactive children of the bar call `.occlude()` so they stay
  clickable. Caption clicks are handled by us (`zoom_window`, `minimize_window`, `remove_window`); restoring a
  maximized window uses `ShowWindowAsync(SW_RESTORE)` through `windows-sys`, because GPUI's Windows `zoom` only
  maximizes. Resize borders and the rounded Windows 11 corners are kept by the OS.
- **macOS:** native traffic lights (positioned at 14,14); the rail leaves room for them.
- **Linux:** client-side decorations; the bar moves the window with `start_window_move` and our buttons act.

Caption buttons are 46 px wide, theme-aware (hover `surface2`, close hover `danger`), with Fluent tooltips.

## Fonts and licenses

Inter 4.1 and JetBrains Mono 2.304 are embedded (`assets/fonts`, SIL OFL 1.1, license texts alongside). If
registration fails the UI falls back to the system UI font. All Rust dependencies are permissive
(Apache-2.0 / MIT / ISC); Lucide icons are ISC (with MIT parts).

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| Ctrl K | Command palette (screens, instances, themes, new instance) |
| Ctrl N | New instance |
| Ctrl , | Settings |
| Alt ← / Alt → | Back / forward |
| Esc | Close overlay, else clear the selection |
