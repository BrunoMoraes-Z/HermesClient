# hermes-app

The Hermes Client binary (`hermes`): the GPUI user interface, wired to the domain crates through the services
layer (`src/services`). Mock data stays available for screenshots and UI work.

## Running

```powershell
$env:CARGO_TARGET_DIR = "target-app"
cargo +1.100.1 run -p hermes-app            # the window opens at 1280×800 (minimum 1024×640)
cargo +1.100.1 test -p hermes-app --lib --tests
cargo +1.100.1 clippy -p hermes-app -p hermes-theme --all-targets -- -D warnings
```

`RUST_LOG=debug` shows missing translations and other diagnostics.

**Data folders in development:** the launcher keeps its data next to the executable, so `cargo run` uses
`<target dir>/debug/data`, `config` and `cache` (e.g. `target-app/debug/data`). If you already have data in the
`%LOCALAPPDATA%\HermesClient` / `%APPDATA%\HermesClient` folders, the first run offers to move it there; choose
*Keep current location* to keep using it (remembered in `<target dir>/debug/hermes.toml`), or set
`HERMES_DATA_DIR`. Tests never use these folders: they always work on temporary directories.

| Variable / argument | Effect |
|---|---|
| `--mock` or `HERMES_MOCK=1` | Mock data (no disk/network access, settings kept in memory) |
| `HERMES_DATA_DIR=<dir>` | Everything under `<dir>` (tests, screenshots, power users); otherwise `hermes.toml` next to the exe, else folders next to the exe, else the OS folders (`docs/01-architecture.md` §5.1). Its vault master key uses a separate keyring entry |
| `HERMES_MOCK_DATA_MOVE=<state>` | Mock mode: opens the data location dialog in that state: `offer` (first-run migration), `confirm` (move to a picked folder), `blocked` (a game is running), `moving` (progress, stops at 42 %), `done`, `failed`, `notice` (read-only install folder: system folders in use), `fallback` (same location without the dialog, for Settings → Folders) |
| `HERMES_START_ROUTE=<route>` | Opens a route at startup: `library`, `discover`, `accounts`, `new-instance`, `settings/<page>`, `instance/<id>/<tab>`, `instance/<id>/settings/<general\|java\|sandbox>`, `instance/<id>/content/jarmods` |
| `HERMES_START_TASKS=1` | Opens the tasks popover at startup (screenshots) |
| `HERMES_START_DISCOVER=<technic\|ftb>[/<slug\|id>]` | Discover opens on that source (modpacks) and, with a slug/id, on that pack's details (screenshots) |
| `HERMES_LANGUAGE=<en-US\|pt-BR>` | Mock mode: UI language (screenshots; otherwise the OS locale is followed) |
| `HERMES_MOCK_JARMODS=mismatch` | Mock mode: the 1.2.5 instance's ModLoader is a 1.2.4 build (version mismatch warning, screenshots) |
| `HERMES_SKIN_VIEW=<yaw°>[,<pitch°>]` | Opens the 3D skin preview at that angle (screenshots; 0 = front, 180 = back) |
| `HERMES_MOCK_LOGIN=not-approved` | Mock mode: the Microsoft login modal shows the "client ID not approved by Mojang" error (screenshots) |
| `HERMES_MOCK_LOGS=long` | Mock mode: the running session's log is 40× longer (console scrolling, follow/jump to latest, screenshots) |
| `HERMES_MOCK_MANUAL=job` | Mock mode: adds a content install that failed on a file its author only allows to download manually (tasks panel / toast action buttons, screenshots) |
| `HERMES_MOCK_TRAY=1` | Mock mode: "Minimize to system tray on close" is on (tray icon and menu with mock instances/accounts, screenshots) |
| `HERMES_DOWNLOADS_DIR=<dir>` | Folder watched for manual downloads instead of the user's Downloads folder (end-to-end checks, screenshots) |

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
  fight version conflicts between GPUI and the component library (`docs/01-architecture.md` §3.1).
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
| `lib.rs` / `main.rs` | Bootstrap: tokio runtime, single-instance check, fonts, gpui-component init, settings, i18n, theme, key bindings, lifecycle, tray, window |
| `lifecycle` | Main window and process lifetime: close button (close or hide to the tray), headless while games run, quit with confirmation (see *Closing the window and the system tray*) |
| `tray` | System tray (Windows, `tray-icon` + `muda`): icon, tooltip, context menu built from `tray::model` (pure, unit-tested) and kept in sync with instances/accounts/sessions/language |
| `single_instance` | One launcher per data root (Windows named event): a second `hermes.exe` shows the running launcher's window and exits |
| `rt` | tokio ⇄ GPUI bridge (own implementation of the `gpui_tokio` idea, §4): `Tokio` global, `rt::spawn` / `rt::spawn_blocking` return a `gpui::Task`; dropping it aborts the tokio task |
| `theme` | Maps `hermes_theme::Theme` tokens to a `Palette` of GPUI colors (`ActiveTheme` global) and to gpui-component's `Theme` |
| `settings` | `AppSettings` global: `hermes_store::GlobalConfig` (`config.toml`), theme registry (built-in + `<data>/themes/*.toml`), save on change (tokio blocking pool) |
| `i18n` | Fluent bundles, locale negotiation, locale-aware number formatting |
| `assets` | Asset source (full Lucide catalog) and embedded fonts |
| `model` | View models rendered by the screens |
| `mock` | Mock data (`--mock`) |
| `services` | **Extension point.** `Services` global (data dirs, HTTP, `InstanceRepo`, `IconLibrary`, `MetaClient`, `ModrinthClient`, `Downloader`, `AccountManager`, tokio handle) and `AppModels` global with the observable entities: `InstanceList`, `JobManager`, `AccountStore`, `RunningSessions`, `Settings`, `Toasts` |
| `services::jobs` | Job queue: per-instance lock, max 4 in parallel, progress pulled at 20 Hz, cancel, retry, failures as `UserFacingError` |
| `services::launch` | Adapter over `hermes-launch` (`prepare` → `launch` → `GameEvent` stream, kill) |
| `services::{content, servers, controls, logs, java}` | Blocking/async domain helpers of the instance tabs (lock index + Modrinth update check, `servers.dat` + ping, `options.txt` keybinds, log parsing/history, Java helpers) |
| `services::{manual, missing_files}` | Pending manual downloads ("Blocked mods", `docs/03` §5.2.3): per-instance list in `<instance>/.hermes/manual-downloads.json`, hash matching (SHA-1, else CurseForge fingerprint; never by name), Downloads polling watcher (every 2 s while anything is pending; complete files only: unchanged size/mtime across two polls, `.crdownload`/`.part`/`.tmp` ignored, each stamp hashed once), zip-slip-safe placement + `hermes.lock` update, drag and drop classification (validated zip, resource/shader pack scanner, no overwrite), launch guard ("Show" / "Launch anyway") |
| `services::tokens` | `hermes-auth` `TokenStore` backed by the `hermes-store` encrypted vault |
| `app` | Root view `HermesApp`: `Route` enum (incl. modal routes), history (Alt ←/→), overlays, context menu, per-screen state (`HermesApp::screen`) |
| `ui::shell`, `ui::tasks`, `ui::menu` | Rail, top bar (breadcrumb, Ctrl K, running pill with stop, tasks badge), command palette; tasks popover and toasts; context menu |
| `ui::window_controls` | Custom title bar: drag region and caption buttons |
| `ui::library` | Library: real groups (+ "Ungrouped"), filters, fixed 126 px cards or 56 px list rows, context menu, drag cards between groups, empty state |
| `ui::instance*` | Instance header (stats, Play + menu, more menu) and the Content, Worlds, Servers, Controls, Logs and Settings (General / Java and memory / Sandbox and network) tabs |
| `ui::instance_worlds` | Worlds tab: `saves/` list from `level.dat` (GZIP NBT via `hermes_instance::worlds`), backup to zip (job, rotated in `<instance>/.hermes/backups/`), restore (never overwrites), copy to another instance (job), move to trash with Undo, per-world data packs (enable/disable in `level.dat`, add, remove) |
| `ui::technic_install` | Technic from Discover: details (Platform API + Solder builds), install job into a new instance (Solder mods MD5-verified, pack zip otherwise, zip-slip-safe extraction, `bin/modpack.jar` → jar mod / Forge through `hermes_launch::legacy`) |
| `ui::missing_files` | Content tab "Missing files" section ("Open download page", "Locate file…" with hash check, "Check Downloads again", "Open all pages", remove), files dropped onto the window (instance page: pending files first, then content; elsewhere modpacks open the import), `ErrorAction` buttons of failed jobs in the tasks panel |
| `ui::{discover, new_instance, icon_picker, accounts, settings_pages::*}` | Routed screens (entry points `render(app, window, cx)`) |
| `ui::settings_view` | Settings: Appearance (6 themes live, accent, language, follow system, density, reduce motion) |
| `ui::{skin_view, skin_store, skin_art}` | 3D skin preview (`hermes-skin-render` frame per animation tick, drag/inertia/double-click reset, idle arm bob + cape sway, reduce motion), static 3D library thumbnails, heads (rail, account rows), cape thumbnails; shared texture store (`hermes_auth::TextureCache`, `<cache>/textures`); procedural default/test skins and capes (mock mode) |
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

## Closing the window and the system tray

Games run in a kill-on-close Job Object owned by the launcher process, so the launcher keeps its process alive
while a game runs (details: `docs/01-architecture.md` §3.9):

- **Default:** the close button (and Alt+F4) closes the window. If no game is running or launching, the launcher
  quits. Otherwise it keeps running without a window and quits about 2 s after the last game exits (play time and
  logs are already written by then). Starting `hermes.exe` again meanwhile reopens the window in that process.
- **Settings → Behavior → "Minimize to system tray on close"** (`[behavior] close_to_tray`, off by default,
  applied live, Windows only for now): a tray icon appears; the close button hides the window. Left-click the
  icon to restore it (same page, same bounds). Right-click it for *Open Hermes Client*, *Play* (recent instances
  first, 10 + *More…*), *Account* (switch the default account or offline profile; offline profiles play offline
  under their name), *Stop <game>* and *Quit*. Quitting with games running asks first and stops them.
- **Single instance:** one launcher per data root. Separate `HERMES_DATA_DIR` roots run side by side; mock mode
  never checks.

Crates: `tray-icon` 0.27 (re-exports `muda` 0.22 as `tray_icon::menu`), MIT OR Apache-2.0, Windows target only.
On Linux they would pull GTK/libappindicator; there the setting is shown disabled.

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
