<p align="center">
  <img src="assets/branding/logo-256.png" width="112" alt="Hermes Client logo">
</p>

<h1 align="center">Hermes Client</h1>

<p align="center">
  A fast, secure Minecraft: Java Edition launcher written in Rust.<br>
  Every game instance runs inside an operating-system sandbox.
</p>

<p align="center">
  <img alt="Status: pre-alpha" src="https://img.shields.io/badge/status-pre--alpha-orange">
  <img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-blue">
  <img alt="Rust 1.100" src="https://img.shields.io/badge/rust-1.100-dea584">
  <img alt="Platform: Windows first" src="https://img.shields.io/badge/platform-Windows%20first-0078d4">
</p>

<p align="center">
  <img src="assets/screenshots/library.png" alt="Hermes Client library" width="860">
</p>

---

> [!WARNING]
> Hermes Client is in **early development (pre-alpha)**. Minecraft already launches inside the sandbox on Windows: vanilla from beta 1.7.3 to 26.x, Fabric, Quilt, Forge (1.2.5 to 1.20.1), NeoForge, ModLoader, and old Technic/MultiMC packs such as Tekkit Classic. Microsoft login is waiting for Mojang to approve the app, and no release has been published yet. See [Roadmap](#roadmap).

## Why Hermes?

Launchers like Prism Launcher made managing many Minecraft instances easy. Hermes keeps that workflow (instances, groups, modpacks from every major platform, full control over Java) and adds what recent malware campaigns showed is missing: **isolation**.

Compromised mods (for example *fractureiser*) and malicious resource packs (for example *Minecraft2Shell*) can steal browser cookies, Discord tokens and launcher credentials, or drop and run programs. In Hermes, the game only sees its own instance folder:

- **No access to your files**: browsers, documents and other instances are out of reach.
- **No child processes**: a mod or exploit cannot start `cmd`, PowerShell or a downloaded `.exe`.
- **Controlled network**: allow everything, only listed servers, or nothing.
- **Mediated actions**: opening links or reading the clipboard asks you first.
- **Pre-launch scanning**: hashes are checked against Modrinth/CurseForge, and jars and resource packs are scanned for known malware patterns.

## Features

| Area | What you get | Status |
|---|---|---|
| Instances | Create any version (alpha/beta to latest) with Fabric, Quilt, Forge or NeoForge; groups; duplicate; play time per instance and in total | Done |
| Content | Enable/disable/update/remove mods, change versions, batch actions, hash verification, Modrinth update checks | Done |
| Modpacks | Modrinth (`.mrpack`), CurseForge, Technic, FTB (import) with zip-slip-safe extraction | `.mrpack`, CurseForge, Technic (incl. Solder) and MultiMC/Prism imports done; FTB browse only |
| Discover | Search mods, modpacks, resource packs, shaders and data packs on Modrinth and CurseForge, with dependency resolution and the CurseForge manual-download flow | Done (CurseForge needs an API key) |
| Servers | Edit `servers.dat`, ping servers (modern and legacy protocol), join directly | Done |
| Controls | Remap vanilla keybinds in `options.txt` (pre-1.13 and modern formats) with conflict detection | Done |
| Java | Auto-detection, managed runtimes (Mojang/Adoptium), memory recommendation, G1/ZGC/Shenandoah presets, JVM argument validation and sanitizing; system JDK 24+ supported in the sandbox | Done |
| Accounts | Microsoft login (browser + PKCE, device code), multiple accounts, offline mode; skins and capes | Done (awaiting Mojang app approval) |
| Sandbox | Windows AppContainer + Job Object + virtual drive, per-instance policy (Strict / Balanced / Off) and permission overrides | Working on Windows |
| Appearance | Themes: Hermes, Light, Dracula, One Dark Pro, Darcula, Classic; accent color; custom TOML themes | Done |
| Languages | English and Portuguese (Brazil), switchable at runtime | Done |

## Screenshots

| Instance content | Appearance | Command palette |
|---|---|---|
| ![Instance content](assets/screenshots/instance-content.png) | ![Appearance](assets/screenshots/appearance.png) | ![Command palette](assets/screenshots/command-palette.png) |

The full UI prototype (all screens and themes) is in [`HermesClient.pen`](HermesClient.pen) (OpenPen), with exports in [`design/screens/`](design/screens).

## Installing

> [!NOTE]
> No release has been published yet. Until then, build from source (below).

Download the latest release from [GitHub Releases](https://github.com/BrunoMoraes-Z/HermesClient/releases) (Windows 10/11, x86_64):

- **Installer** (`HermesClient-<version>-windows-x86_64-setup.exe`): installs for the current user only (no administrator rights), adds a Start menu shortcut and an uninstaller (*Settings → Apps*). Uninstalling keeps your instances and settings unless you choose to delete them.
- **Portable** (`HermesClient-<version>-windows-x86_64-portable.zip`): extract anywhere and run `hermes.exe`.

**Where your data lives:** in folders next to `hermes.exe` — `data` (instances, Java, libraries, accounts), `config` (settings, themes) and `cache` — created on first run, for both the installer and the portable zip. If the launcher's folder is not writable (for example under `Program Files`), Hermes uses `%LOCALAPPDATA%\HermesClient` and `%APPDATA%\HermesClient` instead and tells you once. If you used an earlier version, Hermes offers to move your existing data from those folders (or keep using them). You can see the folders, open them and move everything to another location in *Settings → Downloads and storage → Folders*; the choice is saved in `hermes.toml` next to `hermes.exe`. Updates never touch these folders.

Hermes checks for updates in *Settings → About & updates* (automatically at startup, unless disabled). Updates are signed: the launcher verifies the release manifest's Ed25519 signature and every package's SHA-256 before installing, never installs an older version, and only restarts when you click *Restart to update*. You can choose the *Stable* or *Pre-release* channel. Release builds are not Authenticode-signed yet, so Windows SmartScreen may warn on first run; `SHA256SUMS.txt` and `latest.json.minisig` on each release let you verify the download. Maintainers: see [`docs/06-release.md`](docs/06-release.md).

## Building from source

**Requirements:** Windows 10/11 (macOS and Linux build, but the sandbox only supports the *Off* profile there for now) and Rust **1.100.1**. The toolchain is pinned in `rust-toolchain.toml`, so `rustup` installs it automatically.

```bash
git clone https://github.com/BrunoMoraes-Z/HermesClient.git
cd HermesClient
cp .env.template .env        # optional: fill in API credentials (see below)
cargo run -p hermes-app      # starts the launcher
cargo test --workspace --lib --tests
```

### Configuration (`.env`)

Online features need credentials that belong to **your own** application registrations. They are read from the environment or from a `.env` file next to the executable or in the working directory. `.env` is git-ignored; [`.env.template`](.env.template) lists the variables:

| Variable | Purpose |
|---|---|
| `HERMES_MSA_CLIENT_ID` | Microsoft Entra ID application (client) ID, approved by Mojang for the Minecraft Services API. Without it, only offline accounts are available. |
| `HERMES_MSA_SCOPE` | Optional OAuth scope override (default `XboxLive.signin offline_access`). |
| `HERMES_CURSEFORGE_API_KEY` | CurseForge API key for this application. Without it, CurseForge is disabled and Modrinth keeps working. |

### Release builds (`justfile`)

The [`justfile`](justfile) needs only [`just`](https://github.com/casey/just) and PowerShell 7, no plugins:

| Command | What it does |
|---|---|
| `just release` | Release build with the `HERMES_*` credentials from `.env` compiled in (as `HERMES_BUILD_*`), then a ready-to-run folder in `dist/` (`hermes.exe`, license files). Data folders created there by earlier runs are kept |
| `just release-env` | Same, without compiled-in credentials; `.env` is copied into `dist/` next to `hermes.exe` and read at startup |
| `just package` / `just package-portable` | Installer + portable zip (or only the zip) in `dist/`, with credentials compiled in |
| `just env-check` | Lists which variables the env file provides (names only, never values) |
| `just check` | Format check, clippy and tests, as in CI |

Use another file with `just env_file=path\to\prod.env release`. Variables set at runtime (environment or a `.env` next to the exe) always override compiled-in values. Anything compiled in can be extracted from the binary, so only embed credentials meant for distribution with the app. The release workflow does the same from the optional `HERMES_MSA_CLIENT_ID`, `HERMES_MSA_SCOPE` and `HERMES_CURSEFORGE_API_KEY` repository secrets.

Never reuse client IDs or API keys issued to other launchers: it breaks their terms of use and can get both applications blocked.

## Architecture

A Cargo workspace with small crates and strict dependency boundaries. Only `hermes-app` knows about the UI, and the sandbox has no network code.

| Crate | Responsibility |
|---|---|
| [`hermes-core`](crates/hermes-core) | Shared domain types: instance config, `LaunchPlan`, sandbox policy, jobs, localizable messages, secrets |
| [`hermes-store`](crates/hermes-store) | Data directories, atomic writes, schema migrations, encrypted secret vault (OS keyring), content-addressed store |
| [`hermes-net`](crates/hermes-net) | HTTP client, resumable hash-verified downloads with retries, HTTP cache, rate limiting |
| [`hermes-meta`](crates/hermes-meta) | Mojang version manifest, version JSON, rules, `inheritsFrom`, natives, assets, Fabric/Quilt/Forge/NeoForge metadata |
| [`hermes-java`](crates/hermes-java) | Java discovery and validation, managed runtimes, memory and GC presets, JVM argument validation |
| [`hermes-auth`](crates/hermes-auth) | Microsoft → Xbox Live → XSTS → Minecraft login, token refresh, offline accounts, skins and capes |
| [`hermes-platforms`](crates/hermes-platforms) | Modrinth, CurseForge, Technic and FTB clients; safe `.mrpack` / CurseForge pack parsing |
| [`hermes-instance`](crates/hermes-instance) | Instances and groups, play time, content and metadata, `servers.dat` (NBT), server ping, keybinds, icons, resource pack scanner |
| [`hermes-sandbox`](crates/hermes-sandbox) | Runs a `LaunchPlan` confined (AppContainer, Job Object, ACL grants) |
| [`hermes-launch`](crates/hermes-launch) | Launch pipeline: resolve, download, verify, build the `LaunchPlan` (in progress) |
| [`hermes-theme`](crates/hermes-theme) | Theme model, built-in themes, user themes and WCAG contrast checks |
| [`hermes-update`](crates/hermes-update) | Signed self-update: release manifest (minisign/Ed25519), version checks, staged download, installer/portable apply with rollback |
| [`hermes-app`](crates/hermes-app) | The GPUI desktop app (gpui-component), Fluent i18n, custom title bar |

Design documents:

- [`docs/00-overview.md`](docs/00-overview.md): product overview and screen map
- [`docs/01-architecture.md`](docs/01-architecture.md): architecture and launch pipeline
- [`docs/02-sandbox.md`](docs/02-sandbox.md): threat model and sandbox design
- [`docs/03-integrations.md`](docs/03-integrations.md): Microsoft auth, Mojang metadata, loaders and content platforms
- [`docs/04-java-and-instances.md`](docs/04-java-and-instances.md): Java, instances, servers and keybinds
- [`docs/05-design-system.md`](docs/05-design-system.md): design tokens, themes and components
- [`docs/06-release.md`](docs/06-release.md): Windows packaging, release process, update manifest and signing key

## Roadmap

- [x] Specs, threat model and UI prototype
- [x] Domain crates: storage, networking, metadata, Java, auth, platforms, instances
- [x] Windows sandbox prototype: Java runs inside the AppContainer (JDK 8–23)
- [x] Desktop shell: library, instance view, themes, English/Portuguese, custom title bar
- [x] Launch pipeline (`hermes-launch`), including Forge/NeoForge installers running inside the sandbox
- [x] Sandbox virtual drive: JDK 24+ (managed or system) and `toRealPath()` inside the AppContainer
- [x] Legacy versions: 1.2.5–1.5.2 jar-mod Forge, FML runtime libraries, Forge 1.6–1.12.2, library corrections
- [x] UI wired to the domain crates: library, instance tabs, discover, new instance, accounts and skins, settings
- [x] Fabric/Quilt inside the sandbox (launcher-owned NIO writability shim)
- [x] ModLoader, legacy skin/cape/sound fixes (launcher-owned Java agent), MultiMC/Prism and Technic imports, worlds tab
- [x] Jar mods tab (ModLoader, ModLoaderMP), legacy skins under network-blocked sandboxes, CurseForge modpacks tested live
- [ ] Network allow-list for servers (WFP), Linux (bubblewrap/Landlock) and macOS sandboxes
- [x] Windows installer and portable zip, signed auto-update (stable and pre-release channels)
- [ ] Authenticode signing; Linux and macOS packages

## Contributing

Contributions are welcome once the first alpha is out. Project rules (language policy, licensing, crate boundaries) are in [`CLAUDE.md`](CLAUDE.md). In short:

- Code, comments and docs are in English; UI strings go through Fluent (`crates/<crate>/locales/{en-US,pt-BR}`).
- Dependencies must be permissively licensed (checked with `cargo deny check licenses`). GPL code, for example from other launchers, must not be copied.

## License

Licensed under the [Apache License, Version 2.0](LICENSE). See [`NOTICE`](NOTICE).

The "Hermes Client" name and logo are not covered by the license.

*Minecraft is a trademark of Mojang Synergies AB. Hermes Client is not an official Minecraft product and is not approved by or associated with Mojang or Microsoft.*
