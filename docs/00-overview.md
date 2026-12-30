# Hermes Client — Overview

> Status: **pre-alpha**. The specification phase is over and the building blocks are implemented and tested:
> the domain crates (storage, networking, metadata, Java, auth, platforms, instances), a Windows sandbox prototype
> (AppContainer + Job Object) and the desktop shell (Library, instance view, themes, English/Portuguese, custom
> title bar). The UI still runs on mock data and the game cannot be launched yet (`hermes-launch` is in progress).
> See the roadmap in [`README.md`](../README.md).
> UI prototype: `HermesClient.pen` (OpenPen). Exported PNGs in `design/screens/`.

## 1. What it is

Hermes Client is a desktop launcher for Minecraft: Java Edition, written in **Rust** with a **GPUI** user interface
(GPUI Kit / gpui-component). It follows the Prism Launcher philosophy of "works first": isolated instances, groups,
modpacks from several platforms and full control over Java. Its look is inspired by the Modrinth app. Hermes is an
independent implementation: no code is taken from Prism Launcher/MultiMC or any other GPL launcher.

**What sets it apart:** every instance runs inside an **operating-system sandbox**. Malicious mods (cookie/token
stealers, droppers such as fractureiser) cannot see anything outside the instance folder.

**License:** Apache License 2.0 (`LICENSE`, `NOTICE`). Dependencies must be permissively licensed (allow-list in
`deny.toml`); GPL/LGPL/AGPL code and dependencies are not allowed. The "Hermes Client" name and logo are not
licensed.

**Languages:** the repository (code, comments, docs) is in English. The UI is localized in English (`en-US`,
default and fallback) and Brazilian Portuguese (`pt-BR`) with Project Fluent, switchable at runtime.

## 2. Functional scope (v1)

| Area | Features |
|---|---|
| Library | Instances in a grid/list, collapsible groups (categories), loader filter, sorting, status (running, update available, installing, scanner alerts), play time per instance and in total |
| Create instance | Name, icon, group, sandbox profile, game version (release/snapshot/beta/alpha/experimental), loader (None/Fabric/Quilt/Forge/NeoForge) and loader version, automatic Java |
| Import | `.zip`/`.mrpack`/CurseForge file, Modrinth, CurseForge, Technic, FTB (current and Legacy), Prism/MultiMC instances (from their documented on-disk format) |
| Discover | Search for modpacks, mods, resource packs, shaders and data packs on Modrinth and CurseForge (Technic/FTB: modpacks). When opened from an instance, game version and loader are locked |
| Instance content | Mods/resource packs/shaders: enable/disable (`.disabled`), remove, update, change version, batch actions, hash verification status |
| Servers | Edit `servers.dat` (NBT): add, edit, remove, reorder, status ping, join directly (Quick Play / `--server`) |
| Controls | Remap vanilla keybinds in `options.txt` (LWJGL2 format before 17w43a and `key.keyboard.*` afterwards), conflict detection. Mod keybinds in BETA (read-only/preserved at first) |
| Java and memory | JVM detection, managed downloads (Hermes-managed runtimes are the default, see §5), Xms/Xmx with a recommendation, GC presets, CDS, arguments validated before launch, environment variables, Global → Instance inheritance |
| Sandbox | Profiles Strict/Balanced/Off, per-resource permissions (files, network, microphone, clipboard, links, child processes), extra mapped folders, pre-launch scanner, violation report |
| Accounts | Microsoft (system browser + PKCE, device code as an alternative), multiple accounts, offline account |
| Skins | 3D preview, Classic (4 px) / Slim (3 px) model, second layer, local skin library, cape switching, upload from file or URL |
| Logs | Live console with colored levels, sandbox events in the same stream, session history |
| Appearance | Themes Hermes (default), Light, Dracula, One Dark Pro, Darcula, Classic; accent color; density; reduce motion; language; TOML themes |
| Tasks | Single panel for downloads/installs/scans with pause, retry and actionable errors |
| Window | Custom, theme-aware title bar: the top bar doubles as the window caption (drag, snap, minimize/maximize/close) |

**Bedrock Edition (Windows only):** a Bedrock instance is a shortcut to the one Microsoft Store install of *Minecraft for Windows* (`docs/03-integrations.md` §12). Hermes detects it, plays it (main menu, a saved world or server) and counts play time. It does not download, version, isolate or sandbox it.

**Out of scope for v1:** Bedrock version switching or isolated Bedrock instances, server hosting, world editor, modpack publishing.

## 3. Screen map (prototype)

| # | Frame in the `.pen` | Purpose |
|---|---|---|
| — | `Logo/Mark`, `App icon 256` | App icon (an H with a wing — Hermes, the messenger) |
| 01 | Library | Home screen |
| 02 | New instance | Creation modal; the sidebar also leads to the import flows |
| 03 | Instance · Content | Mods table + batch action bar |
| 04 | Instance · Servers | List + side editor, sandbox network policy visible |
| 05 | Instance · Controls | Keybinds by category, key capture, conflict |
| 06 | Instance · Settings · Java | Installations, memory, GC, validated arguments |
| 07 | Instance · Settings · Sandbox | Profile, permissions, extra folders, scanner |
| 08 | Discover · Mods | Search with the instance context |
| 09 | Accounts and Skins | Accounts, 3D preview, skin library, capes |
| 10 | Settings · Appearance | Themes and visual preferences |
| 11 | Instance · Logs | Console with sandbox events |
| 12 | Microsoft sign-in | Step-by-step authentication flow + device code |
| 13 | Theme · Light / Dracula / One Dark Pro | The same Library in the other themes (proof of the tokens) |
| 14 | Tasks panel | Popover of the downloads button |
| 15 | Instance icon | Picker: modpack icons (saved on install), built-in icons, user icons and a file picker |

Adopted rule: **no menu without a function**. Every navigation item, tab and button in the prototype corresponds
to a feature in the table above.

Implemented so far in `hermes-app` (on mock data): 01 Library, 02 New instance, 03 Instance · Content (header with
play-time stats and the icon pencil), 10 Settings · Appearance, 14 Tasks panel and the command palette. The other
screens show an "under construction" placeholder.

## 4. Documents

| File | Contents |
|---|---|
| [`00-overview.md`](00-overview.md) | This document: product, scope, screen map, status, open decisions |
| [`01-architecture.md`](01-architecture.md) | Cargo workspace, GPUI + tokio, jobs, on-disk layout, launch pipeline, downloads, persistence and secrets, i18n, tests, packaging |
| [`02-sandbox.md`](02-sandbox.md) | Threat model, AppContainer/Job Objects and the virtual drive (Windows), bubblewrap/Landlock (Linux), macOS, broker, network, scanner |
| [`03-integrations.md`](03-integrations.md) | Microsoft/Xbox/Minecraft auth, skins/capes, piston-meta, loaders, Modrinth, CurseForge, Technic, FTB |
| [`04-java-and-instances.md`](04-java-and-instances.md) | Java detection and selection, memory/GC, servers (`servers.dat`), keybinds (`options.txt`), content |
| [`05-design-system.md`](05-design-system.md) | Tokens, themes, components, interaction patterns, accessibility, shortcuts |

Per-crate details (APIs, test results) live in each crate's `README.md` where one exists (for example
`crates/hermes-app/README.md`, `crates/hermes-sandbox/README.md`). Project rules for contributors are in
[`CLAUDE.md`](../CLAUDE.md).

## 5. Critical decisions (consolidated)

Decided since the first version of these documents:

- **License:** Apache-2.0; permissive dependencies only (`cargo deny check licenses`); never copy GPL code.
- **GPUI version:** `gpui-kit = "=0.13.0"` (gpui-component 0.13, which pins the published GPUI snapshot
  `gpui-pre 0.3.16`). Toolchain pinned to Rust **1.100.1** (`rust-toolchain.toml`) because `gpui-pre-macros` needs it.
- **Language policy:** English repository; en-US/pt-BR UI with Fluent; domain crates return
  `hermes_core::Message` through `hermes_core::Localize` instead of building text.
- **Credentials:** read from the environment or from a git-ignored `.env` file (template: `.env.template`):
  `HERMES_MSA_CLIENT_ID`, `HERMES_MSA_SCOPE` (optional), `HERMES_CURSEFORGE_API_KEY`. Client IDs and API keys of
  other launchers are never reused.
- **Secrets:** encrypted vault (`secrets.vault`, XChaCha20-Poly1305) whose 256-bit key lives in the OS keyring;
  the Microsoft refresh token and the Minecraft session token go into the vault.
- **Windows sandbox:** AppContainer + Job Object, with the Hermes data root exposed through a **virtual drive**
  (a drive letter mapped for the duration of a session) so `toRealPath()` and JDK 24+ work inside the AppContainer,
  and Hermes-managed Java runtimes by default. See `01-architecture.md` §5.1.1 and `02-sandbox.md` §2.8.

Still open:

1. **Microsoft client ID:** new apps need Mojang's approval (`aka.ms/mce-reviewappid`). Without it, login fails
   with 403. **Request it now**, because it is on the critical path. Until then only offline accounts work.
2. **CurseForge API key:** it is per application, needs its own request and must never go into the repository
   (it goes into `.env`). Without it, CurseForge is disabled and Modrinth keeps working.
3. **Loader metadata (Forge/NeoForge):** the current implementation uses the upstream APIs; installing modern
   Forge/NeoForge still requires running the installer processors headless inside the sandbox (TODO in
   `hermes-meta`). Reusing Prism's meta would require authorization and is not planned.
4. **FTB:** import only, until there is formal authorization for direct downloads.
5. **Offline account:** require at least one Microsoft account that owns the game (Prism's model). Recommended.
6. **Windows sandbox:** AppContainer vs. LPAC and compatibility with GPU drivers (OpenGL/LWJGL inside the
   AppContainer is still unvalidated). Validate with the technical prototype before freezing the architecture
   (see `02-sandbox.md`).
