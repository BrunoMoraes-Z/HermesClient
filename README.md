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
> Hermes Client is in **early development (pre-alpha)**. The building blocks are implemented and tested, but the UI still runs on mock data and the game cannot be launched yet. See [Roadmap](#roadmap).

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
| Instances | Create any version (alpha/beta to latest) with Fabric, Quilt, Forge or NeoForge; groups; duplicate; play time per instance and in total | Core done, UI in progress |
| Content | Enable/disable/update/remove mods, change versions, batch actions, hash verification | Core done, UI in progress |
| Modpacks | Modrinth (`.mrpack`), CurseForge, Technic, FTB (import) with zip-slip-safe extraction | Core done |
| Discover | Search mods, modpacks, resource packs, shaders and data packs on Modrinth and CurseForge | Core done, UI planned |
| Servers | Edit `servers.dat`, ping servers (modern and legacy protocol), join directly | Core done, UI planned |
| Controls | Remap vanilla keybinds in `options.txt` (pre-1.13 and modern formats) with conflict detection | Core done, UI planned |
| Java | Auto-detection, managed runtimes (Mojang/Adoptium), memory recommendation, G1/ZGC/Shenandoah presets, JVM argument validation and sanitizing | Core done, UI planned |
| Accounts | Microsoft login (browser + PKCE, device code), multiple accounts, offline mode; skins and capes | Core done, UI planned |
| Sandbox | Windows AppContainer + Job Object, per-instance policy (Strict / Balanced / Off) | Windows prototype done |
| Appearance | Themes: Hermes, Light, Dracula, One Dark Pro, Darcula, Classic; accent color; custom TOML themes | Done |
| Languages | English and Portuguese (Brazil), switchable at runtime | Done |

## Screenshots

| Instance content | Appearance | Command palette |
|---|---|---|
| ![Instance content](assets/screenshots/instance-content.png) | ![Appearance](assets/screenshots/appearance.png) | ![Command palette](assets/screenshots/command-palette.png) |

The full UI prototype (all screens and themes) is in [`HermesClient.pen`](HermesClient.pen) (OpenPen), with exports in [`design/screens/`](design/screens).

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
| [`hermes-app`](crates/hermes-app) | The GPUI desktop app (gpui-component), Fluent i18n, custom title bar |

Design documents (currently in Portuguese, English translation in progress):

- [`docs/00-visao-geral.md`](docs/00-visao-geral.md): product overview and screen map
- [`docs/01-arquitetura.md`](docs/01-arquitetura.md): architecture and launch pipeline
- [`docs/02-sandbox.md`](docs/02-sandbox.md): threat model and sandbox design
- [`docs/03-integracoes.md`](docs/03-integracoes.md): Microsoft auth, Mojang metadata, loaders and content platforms
- [`docs/04-java-e-instancias.md`](docs/04-java-e-instancias.md): Java, instances, servers and keybinds
- [`docs/05-design-system.md`](docs/05-design-system.md): design tokens, themes and components

## Roadmap

- [x] Specs, threat model and UI prototype
- [x] Domain crates: storage, networking, metadata, Java, auth, platforms, instances
- [x] Windows sandbox prototype: Java runs inside the AppContainer (JDK 8–23)
- [x] Desktop shell: library, instance view, themes, English/Portuguese, custom title bar
- [ ] Launch pipeline (`hermes-launch`), including Forge/NeoForge installers inside the sandbox
- [ ] Sandbox: support for JDK 24+ and mod loaders (path resolution inside the AppContainer)
- [ ] Wire the UI to the domain crates; remaining screens (servers, controls, Java, sandbox, logs, discover, accounts and skins)
- [ ] Network allow-list for servers (WFP), Linux (bubblewrap/Landlock) and macOS sandboxes
- [ ] Installers and signed auto-update

## Contributing

Contributions are welcome once the first alpha is out. Project rules (language policy, licensing, crate boundaries) are in [`CLAUDE.md`](CLAUDE.md). In short:

- Code, comments and docs are in English; UI strings go through Fluent (`crates/<crate>/locales/{en-US,pt-BR}`).
- Dependencies must be permissively licensed (checked with `cargo deny check licenses`). GPL code, for example from other launchers, must not be copied.

## License

Licensed under the [Apache License, Version 2.0](LICENSE). See [`NOTICE`](NOTICE).

The "Hermes Client" name and logo are not covered by the license.

*Minecraft is a trademark of Mojang Synergies AB. Hermes Client is not an official Minecraft product and is not approved by or associated with Mojang or Microsoft.*
