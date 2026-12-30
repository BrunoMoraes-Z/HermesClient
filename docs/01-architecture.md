# Hermes Client — Architecture Document

| Field | Value |
|---|---|
| Document | 01-architecture |
| Status | Living document. Originally written during the documentation phase; updated as the implementation progresses (domain crates, Windows sandbox prototype and desktop shell implemented; launch pipeline in progress) |
| Date | 2026-12-07 |
| Scope | Overall architecture, Cargo workspace, UI model (GPUI), async runtime, on-disk layout, launch pipeline, downloads, persistence and secrets, localization, observability, quality, packaging |
| Out of scope | Details of the security sandbox (own document: `02-sandbox.md`), detailed visual design (`05-design-system.md`), full specification of the modpack platform APIs (`03-integrations.md`) |

> Convention: items marked **[to be confirmed]** are points where the information was not verified against a primary source or depends on an external decision/negotiation. Endpoints and APIs cited without that mark were verified in December 2026 (GPUI source code in `zed-industries/zed@main`, crates.io and real responses from the metadata servers). Statements about the Hermes code base reflect the repository at the date above.

---

## Contents

1. [High-level view and principles](#1-high-level-view-and-principles)
2. [Cargo workspace and crates](#2-cargo-workspace-and-crates)
3. [UI model with GPUI](#3-ui-model-with-gpui)
4. [Async runtime: tokio and the GPUI executors](#4-async-runtime-tokio-and-the-gpui-executors)
5. [On-disk data layout](#5-on-disk-data-layout)
6. [Launch pipeline](#6-launch-pipeline)
7. [Downloads](#7-downloads)
8. [Persistence of settings and secrets](#8-persistence-of-settings-and-secrets)
9. [Observability, errors, tests, CI, packaging and updates](#9-observability-errors-tests-ci-packaging-and-updates)
10. [Risks and open decisions](#10-risks-and-open-decisions)
11. [References](#11-references)

---

## 1. High-level view and principles

Hermes Client is a desktop launcher for Minecraft: Java Edition (Windows, Linux, macOS), written in Rust, with a GPUI user interface. Functionally it follows Prism Launcher (isolated instances, groups, modpacks from Modrinth/CurseForge/Technic/FTB, standalone mods, every game version from the alphas to the latest, Fabric/Quilt/Forge/NeoForge loaders, Microsoft and offline accounts, skins/capes). What sets it apart is that **every game process runs inside a sandbox** defined by a per-instance policy.

Hermes is licensed under the **Apache License 2.0** (`LICENSE`, `NOTICE`). It is an independent implementation: it relies only on public format/API specifications (documented in `docs/`) and never copies code from Prism Launcher/MultiMC (GPL-3.0) or other GPL launchers. Dependencies must be permissively licensed (§9.4).

```mermaid
flowchart LR
    subgraph UI["Launcher process (hermes-app / GPUI)"]
        V[Views and Entities] --> JM[JobManager]
        JM --> SVC[Domain services<br/>core / instance / launch / platforms / auth]
        SVC --> NET[hermes-net<br/>tokio + reqwest]
        SVC --> ST[hermes-store<br/>disk]
    end
    SVC -- LaunchPlan --> SB[hermes-sandbox]
    SB -- confined spawn --> JVM[(Minecraft JVM)]
    JVM -- stdout/stderr --> SB --> V
    NET <--> EXT[(piston-meta, resources,<br/>Modrinth, CurseForge, ...)]
```

### 1.1 Principles

| Principle | What it means in practice |
|---|---|
| **Secure by default** | Every launch goes through `hermes-sandbox`; there is no code path that runs the JVM "directly". The one exception is Bedrock Edition: Windows starts the Store app, which Hermes cannot sandbox. Every downloaded artifact has its hash verified before use (SHA-1 from Mojang's manifests, SHA-1/SHA-512 from Modrinth, SHA-1/fingerprint from CurseForge). Secrets never go into plain-text files (§8.4). A fixed log4j configuration is always applied. Modpack files are treated as untrusted input (zip-slip, absolute paths, symlinks, size). |
| **Offline-first** | Metadata and artifacts are cached locally with explicit validity. An installed instance launches without network (with an offline account or with a still-valid cached Microsoft token). A network failure degrades to "using cache from <date>", never to a blocking error screen. |
| **The UI never blocks** | No I/O, network, hashing, decompression or large JSON parsing runs on the main thread. The UI only receives progress events that are already aggregated and rate-limited. |
| **Reproducibility** | An instance is described declaratively (`instance.toml`: game version, loader and exact version, list of components with hashes). Given the same `instance.toml` and a content lockfile, the result on disk is identical. Resolved metadata is pinned by hash, not by "latest". |
| **Clear boundaries** | Domain crates do not depend on GPUI. The UI is a client of the services. This enables a CLI/headless mode and window-less tests. |
| **Localizable by construction** | Domain crates never build user-facing text: they return typed errors/enums and, when the user needs an explanation, a `hermes_core::Message` (Fluent id + arguments) through `hermes_core::Localize` (§3.7). |
| **No remote telemetry by default** | Local logs with `tracing`; reports are sent only on an explicit user action. |

### 1.2 Non-goals (for now)

- Managing Bedrock Edition installs (versions, isolation, sandbox): Bedrock is only launched (`docs/03` §12).
- Dedicated server hosting (may come later; the meta pipeline already supports `downloads.server`).
- Cloud sync of instances.

---

## 2. Cargo workspace and crates

### 2.1 Tree

```text
HermesClient/
├── Cargo.toml                 # [workspace] (members = crates/*), [workspace.dependencies], profiles; license = "Apache-2.0"
├── rust-toolchain.toml        # pinned toolchain: 1.100.1 (required by gpui-pre 0.3.16, see §3.1)
├── deny.toml                  # cargo-deny: license allow-list, advisories, sources
├── LICENSE, NOTICE            # Apache-2.0
├── .env.template              # credentials template (HERMES_MSA_CLIENT_ID, ...; see §8.5)
├── crates/
│   ├── hermes-app/            # GPUI binary (`hermes`): windows, views, applied themes, i18n, UI JobManager
│   ├── hermes-core/           # domain: InstanceId, InstanceConfig, LaunchPlan, SandboxPolicy, jobs, Message/Localize, SecretString
│   ├── hermes-store/          # OS paths (DataDirs), TOML/JSON, migrations, atomic writes, secrets (vault + keyring), CAS
│   ├── hermes-net/            # HTTP client, HTTP cache, downloader with hash/resume/mirrors, rate limiting
│   ├── hermes-meta/           # piston-meta, asset index, Fabric/Quilt/Forge/NeoForge meta, profile merge
│   ├── hermes-java/           # discovery, validation and installation of Java runtimes, memory/GC, JVM args
│   ├── hermes-bedrock/        # Bedrock Edition (Windows): detect the Store install, worlds/servers, launch
│   ├── hermes-auth/           # Microsoft (OAuth+PKCE/device code), Xbox Live, XSTS, Minecraft Services, offline, skins
│   ├── hermes-platforms/      # Modrinth, CurseForge, Technic, FTB (current and legacy); pack import/export
│   ├── hermes-instance/       # instances and groups, play time, content, servers.dat, ping, keybinds, icons, scanner
│   ├── hermes-launch/         # pipeline: resolve → download → verify → build LaunchPlan (in progress)
│   ├── hermes-sandbox/        # runs a LaunchPlan under a policy (own document)
│   ├── hermes-servers/        # Server Hub (opt-in): RCON client, Pterodactyl/Pelican Client API, saved connections
│   ├── hermes-local-servers/  # local servers: catalogs (Vanilla/Paper/Fabric/Forge/hybrids), install, run, worlds, plugins
│   ├── hermes-skin-render/    # software rasterizer of the player model (skins, capes, heads); no I/O
│   ├── hermes-theme/          # theme model, built-in themes, user TOML themes, contrast checks
│   └── hermes-update/         # signed self-update (minisign manifest, staging, apply) + `hermes-release` tool
│   # crates with user-facing messages ship crates/<crate>/locales/{en-US,pt-BR}/<crate>.ftl
├── assets/                    # branding (logo PNG/SVG, hermes.ico), screenshots
├── packaging/windows/         # NSIS installer script (docs/06-release.md)
├── scripts/                   # packaging (package-windows.ps1), icon generation, smoke tests
├── .github/workflows/         # ci.yml, release.yml
├── design/screens/            # PNG exports of the prototype (HermesClient.pen)
└── docs/                      # these documents
```

Planned but not created yet: a shared `hermes-testkit` dev crate (manifest fixtures, fake HTTP server, helpers), a top-level `fixtures/` folder with real version/asset index/loader JSONs, and `xtask/` (packaging, fixture refresh, release). Today each crate keeps its own fixtures and tests (`crates/<crate>/tests/`).

Shared external dependency versions are declared in `[workspace.dependencies]` (crates use `dep.workspace = true`); dependencies used by a single crate go in that crate's `Cargo.toml`.

### 2.2 Responsibilities and boundaries

| Crate | Responsibility | Depends on | Must **not** depend on |
|---|---|---|---|
| `hermes-core` | Pure domain types (`InstanceId`, `InstanceConfig`, `GameVersion`, `LoaderKind`, `LaunchPlan`, `SandboxPolicy`, jobs/progress, accounts), `Message`/`Localize` (i18n), `SecretString`. No I/O. Types that cross crate boundaries live here. | `serde`, `thiserror`, `uuid`, `time` | any crate with I/O, GPUI, tokio |
| `hermes-store` | `DataDirs` and their location (next to the executable by default, `hermes.toml` bootstrap file, OS folders, moving the data), atomic TOML/JSON read/write, schema migrations, content-addressed store (CAS), secrets (`VaultStore`, `KeyringStore`), `GlobalConfig` (`config.toml`). | `hermes-core`, `directories`, `toml`, `serde_json`, `keyring`, `chacha20poly1305` | GPUI, `hermes-net` |
| `hermes-net` | `HttpClient` (reqwest), HTTP cache (ETag/Last-Modified), `Downloader` with bounded parallelism, resume, hash verification, mirrors, per-host rate limiting. | `hermes-core`, `hermes-store`, `tokio`, `reqwest`, `sha1`, `sha2` | GPUI |
| `hermes-meta` | Serde types for version manifest v2, version JSON, asset index, loader profiles; `inheritsFrom` merge; rule evaluation; meta cache. | `hermes-core`, `hermes-net`, `hermes-store` | GPUI, `hermes-launch` |
| `hermes-java` | Detect installed JVMs, read `release`/`java -version`, install runtimes (Mojang/Adoptium), pick the runtime for `javaVersion.majorVersion`, memory/GC presets, JVM argument validation. | `hermes-core`, `hermes-net`, `hermes-store` | GPUI |
| `hermes-auth` | Microsoft login flows, token renewal, offline profiles, skins/capes API. Stores tokens through a `TokenStore` trait, to be backed by the encrypted vault in `hermes-app` (§8.4). | `hermes-core`, `hermes-net`, `hermes-store` | GPUI |
| `hermes-platforms` | Modrinth, CurseForge, Technic and FTB clients; parsing/writing of `.mrpack`, CurseForge `manifest.json`, Technic/FTB packs; mod dependency resolution. | `hermes-core`, `hermes-net` | GPUI, `hermes-launch` |
| `hermes-instance` | Instance repository and groups, play time, instance content (mods/resource packs/shader packs), `servers.dat` (NBT), server list ping, `options.txt` keybinds, icons, resource pack scanner. | `hermes-core`, `hermes-store` | GPUI, `hermes-launch` |
| `hermes-launch` | Orchestrates the pipeline (section 6) and produces a `LaunchPlan`; hands it to the sandbox; parses the log. Currently a skeleton that depends only on `hermes-core`. | (planned) `hermes-core`, `hermes-meta`, `hermes-net`, `hermes-store`, `hermes-java`, `hermes-auth`, `hermes-instance`, `hermes-sandbox` | GPUI |
| `hermes-sandbox` | Receives `LaunchPlan` + `SandboxPolicy`, creates the confined process, exposes output streams and control (kill). | `hermes-core`, `tokio` (+ OS crates such as `windows`) | GPUI, network (`hermes-net`) |
| `hermes-servers` | "Server Hub", opt-in (`[features] server_hub` in `config.toml`, default off): async Minecraft RCON client (login, fragmented responses via the sentinel trick, timeouts, reconnection, plain-text warning via `NetworkScope`); Pterodactyl Client API (Pelican-compatible): servers (paginated), resources, power, commands, console websocket (token refresh, reconnection), files (signed download/upload URLs), backups, databases, schedules, allocations, startup variables; HTTP 429 retry, TLS-only (plain HTTP only to localhost when allowed), size limits; saved connections (`<data>/server-hub/connections.toml`, versioned) with passwords/API keys only in the secret vault; `§`/ANSI → styled spans. No UI. | `hermes-core`, `hermes-net`, `hermes-store`, `tokio`, `reqwest`, `tokio-tungstenite` (rustls) | GPUI, `hermes-launch`, `hermes-sandbox` |
| `hermes-local-servers` | Local servers (Minecraft servers run on this PC, `docs/03-integrations.md` §11): version catalogs per server software (Mojang, PaperMC Fill v3, Purpur, Fabric meta, Forge/NeoForge Maven, MohistMC, GitHub releases) with hash verification or TOFU pins; install (Forge/NeoForge installer run sandboxed; Forge 1.3.2–1.5.2 jar-mod merge); `<data>/servers/<id>/hermes-server.toml`; EULA gate; lossless `server.properties` + typed schema; MOTD; icon; process management (stdin console, parsed output via `hermes-servers::log_line`, graceful stop, crash detection, CPU/RAM); worlds and data packs; plugins/mods from Modrinth, Hangar and CurseForge. No UI. Separate from `hermes-servers` because it spawns processes through `hermes-sandbox`. | `hermes-core`, `hermes-store`, `hermes-net`, `hermes-meta`, `hermes-java`, `hermes-sandbox`, `hermes-instance`, `hermes-servers`, `hermes-launch` (legacy jar-mod/FML helpers only) | GPUI |
| `hermes-tunnel` | "Share world", opt-in (`[features] share_world`, default off; `docs/07-share-world.md`): peer-to-peer TCP tunnel over iroh (QUIC, hole punching, n0 relays as encrypted fallback) between a world opened to LAN and remote players. Own invite ticket (`hermes1…`: endpoint id + 128-bit invite secret), handshake with nickname, manual approval, kick/block (persistent blocklist), guest listener on `127.0.0.1` only, reconnection; identity and kept invite secret in the secret vault; LAN port detection from game log lines. No UI. | `hermes-core`, `hermes-store`, `tokio`, `iroh` | GPUI, `hermes-net`, `hermes-launch`, `hermes-sandbox` |
| `hermes-skin-render` | Software renderer of the Minecraft player model (docs/03 §2.5): skin normalization (legacy 64×32), box UV layout, idle pose, z-buffered perspective rasterizer, cape/head thumbnails. Input RGBA, output RGBA/BGRA. | — | GPUI, any I/O |
| `hermes-theme` | Theme token model (semantic colors), the 6 built-in themes (Hermes, Light, Dracula, One Dark Pro, Darcula, Classic), loading/validation of user TOML themes, WCAG contrast checks. | `serde`, `toml` | GPUI (the mapping to GPUI lives in `hermes-app`; decided, see 10.2) |
| `hermes-update` | Launcher self-update (`docs/06-release.md`): fetch and verify the signed release manifest (minisign/Ed25519, public key embedded), SemVer/channel/expiry checks, hash-verified staged download, apply (silent installer or portable executable swap with rollback). Ships the `hermes-release` maintainer tool. | `hermes-core`, `hermes-net`, `ed25519-dalek`, `semver`, `zip` | GPUI |
| `hermes-bedrock` | Bedrock Edition on Windows: package detection, read-only worlds and servers, `minecraft://` links, the game process. No UI, no network. | `hermes-core`, `windows` | GPUI, `hermes-net` |
| `hermes-app` | Binary. GPUI bootstrap, tokio runtime, views/entities, `JobManager`, i18n (Fluent), custom title bar, application of the theme to `gpui-component`. | the crates above (today `hermes-core`, `hermes-store`, `hermes-theme`; the rest as the screens are wired), `gpui-kit` | — |

### 2.3 Dependency diagram

```mermaid
graph TD
    app[hermes-app<br/>GPUI]
    launch[hermes-launch]
    platforms[hermes-platforms]
    instance[hermes-instance]
    auth[hermes-auth]
    java[hermes-java]
    meta[hermes-meta]
    sandbox[hermes-sandbox]
    net[hermes-net]
    store[hermes-store]
    theme[hermes-theme]
    core[hermes-core]

    app --> launch
    app --> bedrock[hermes-bedrock]
    bedrock --> core
    app --> platforms
    app --> instance
    app --> auth
    app --> java
    app --> theme
    app --> store
    app --> update[hermes-update]
    app --> servers[hermes-servers]
    app --> localservers[hermes-local-servers]
    app --> tunnel[hermes-tunnel]
    tunnel --> store
    tunnel --> core
    localservers --> servers
    localservers --> sandbox
    localservers --> java
    localservers --> meta
    localservers --> instance
    localservers --> launch
    servers --> net
    servers --> store
    servers --> core
    update --> net
    update --> core
    launch --> meta
    launch --> java
    launch --> auth
    launch --> instance
    launch --> sandbox
    launch --> net
    launch --> store
    platforms --> net
    instance --> store
    auth --> net
    auth --> store
    java --> net
    java --> store
    meta --> net
    meta --> store
    net --> store
    sandbox --> core
    store --> core
    net --> core
    meta --> core
    java --> core
    auth --> core
    platforms --> core
    instance --> core
    launch --> core
```

Rules (to be checked in CI via `cargo-deny` `[bans]` or a test that reads `cargo metadata`):

1. Only `hermes-app` depends on `gpui`/`gpui-component` (through `gpui-kit`).
2. `hermes-core` depends on no workspace crate and not on tokio.
3. `hermes-sandbox` does not depend on `hermes-net` (the sandbox must not have network capability of its own).
4. No cycles (guaranteed by Cargo, but also no "logical cycles" through global traits).

### 2.4 Service interfaces (illustrative)

```rust
// hermes-core
pub trait ProgressSink: Send + Sync + 'static {
    fn stage(&self, stage: Stage);                 // "Resolving version", "Downloading libraries"...
    fn bytes(&self, done: u64, total: Option<u64>);
    fn items(&self, done: u32, total: u32);
    fn log(&self, level: LogLevel, msg: &str);   // own LogLevel: core does not depend on tracing
}

// hermes-launch
pub struct LaunchRequest {
    pub instance: InstanceId,
    pub account: AccountRef,        // Microsoft or Offline
    pub quick_play: Option<QuickPlay>,
    pub demo: bool,
}

pub trait Launcher {
    async fn prepare(&self, req: LaunchRequest, progress: Arc<dyn ProgressSink>,
                     cancel: CancellationToken) -> Result<LaunchPlan, LaunchError>;
    async fn run(&self, plan: LaunchPlan, policy: SandboxPolicy)
        -> Result<GameProcess, LaunchError>;
}
```

(`async fn` in traits is stable since Rust 1.75; for `dyn` objects `async-trait` (a workspace dependency) or concrete types are used — an implementation detail.)

---

## 3. UI model with GPUI

### 3.1 State of GPUI and gpui-component (verified 2026-12)

- **GPUI** lives in `zed-industries/zed/crates/gpui`. On crates.io the published `gpui` is `0.2.x`, which is stale; Zed's `main` moves fast and changed the bootstrap APIs (e.g. on `main`, creating the `Application` moved to the `gpui_platform` crate, with `gpui_platform::application()`, while `Application::with_platform(...)` stays in `gpui`).
- **gpui-component** (Longbridge) is published as part of the **GPUI Kit** (`gpui-kit` and `gpui-component` 0.13.0 on crates.io, repository `longbridge/gpui-kit`, Apache-2.0). It provides tables and virtualized lists, Dock, forms, inputs, menus, JSON themes with a schema, and Lucide icons.
- **Decision (implemented):** `hermes-app` depends only on **`gpui-kit = "=0.13.0"`**, which pulls in matching versions of `gpui-component 0.13.0`, `gpui-base 0.13.0`, `gpui-kit-assets 0.13.0` and the published GPUI snapshot **`gpui-pre =0.3.16`** (a snapshot of `zed@344bcda`, renamed `gpui`) plus `gpui-pre-platform`. We never follow a floating git revision and never fight version conflicts between GPUI and the component library. Details: `crates/hermes-app/README.md`.
- **Toolchain:** `gpui-pre-macros 0.3.16` uses `str::trim_prefix`, stabilized in Rust 1.100, so the workspace pins **Rust 1.100.1** in `rust-toolchain.toml` (`rust-version = "1.100"` in `Cargo.toml`).

### 3.2 GPUI concepts used (APIs verified in the source code)

| Concept | API | Use in Hermes |
|---|---|---|
| State with identity | `Entity<T>` created with `cx.new(\|cx\| T { .. })`; read with `entity.read(cx)`, write with `entity.update(cx, \|t, cx\| ..)` | Models: `InstanceList`, `JobManager`, `AccountStore`, `InstanceConsole` |
| Weak handle | `entity.downgrade() -> WeakEntity<T>`; `weak.update(cx, ..) -> Result<R>` (error if the entity was released) | Async tasks do not keep views alive |
| Re-render | `cx.notify()` on `Context<T>` | After a model state change |
| Events | `impl EventEmitter<E> for T`, `cx.emit(e)`, `cx.subscribe(&entity, \|this, other, ev, cx\| ..) -> Subscription` | `JobEvent::Finished`, `InstanceEvent::Launched` |
| Observation | `cx.observe(&entity, \|this, other, cx\| ..) -> Subscription` | List view observes `InstanceList` |
| Global state | `trait Global` (marker); `cx.set_global(g)`, `cx.global::<G>()`, `cx.update_global`, `cx.observe_global::<G>(..)` | `GlobalServices`, `GlobalJobs`, `ActiveTheme`, `AppSettings` |
| Task on the UI thread | `cx.spawn(async move \|this, cx\| ..)` on `Context<T>`: the closure receives `WeakEntity<T>` and `&mut AsyncApp`; returns `Task<R>` | Loops that consume progress and update the UI |
| Task with a window | `cx.spawn_in(window, async move \|this, cx\| ..)` with `&mut AsyncWindowContext` | Dialogs, focus |
| Background task | `cx.background_spawn(fut)` (method of the `AppContext` trait, requires `Send + 'static`) or `cx.background_executor().spawn(fut)` | Hashing, decompression, parsing large JSON, directory scans |
| Timer | `cx.background_executor().timer(Duration) -> Task<()>` | Progress throttling, retry backoff |
| `Task` lifecycle | `Task<R>` is a future; **dropping it cancels**; `.detach()` lets it run; `detach_and_log_err(cx)` (trait `TaskExt`, for `Task<Result<..>>`) | Job cancellation; "fire and forget" tasks with logging |
| UI executor | `cx.foreground_executor()`; `AsyncApp::update(\|cx\| ..)` | Access to `App` between awaits |

Important observations, derived from the code:

- The future passed to `cx.spawn` runs **on the main thread** (it is dispatched by the `ForegroundExecutor`) and **does not need to be `Send`**. Therefore no heavy work should be done inside it: only `await` on channels/tasks and entity updates.
- `BackgroundExecutor::spawn` requires `Send + 'static` and runs on GPUI's own pool (the platform dispatcher). That pool **is not a tokio runtime** (see section 4).
- Bootstrap with GPUI Kit (as implemented): `gpui_kit::application()`, `gpui_kit::init(cx)` and a window that mounts the kit's `Root`. `hermes-app/src/lib.rs` contains `extern crate gpui_kit as gpui;` because GPUI's derive macros (`actions!`, `IntoElement`) emit `gpui::` paths — this is the alias GPUI Kit documents. (For reference: crates.io 0.2.x uses `Application::new().run(..)`; Zed's `main` uses `gpui_platform::application().run(..)`.)

### 3.3 View and entity tree

```mermaid
graph TD
    Root[gpui-component Root] --> Shell[AppShell]
    Shell --> TitleBar[Top bar = custom title bar:<br/>breadcrumb, search, running pill, tasks, caption buttons]
    Shell --> Sidebar[Rail: navigation, groups, accounts]
    Shell --> Router[ContentRouter]
    Shell --> TaskPanel[TaskPanel / tasks indicator]
    Router --> Library[LibraryView: grid/list of instances by group]
    Router --> InstanceView[InstanceView: tabs Content, Worlds, Servers, Controls, Logs, Settings]
    Router --> Browse[DiscoverView: Modrinth/CurseForge/... search]
    Router --> NewInstance[NewInstanceWizard: version, loader, loader version]
    Router --> Skins[SkinsView]
    Router --> Settings[SettingsView: Appearance, Java, network, default sandbox]
    InstanceView --> Console[ConsoleView: log colored by level, virtualized]

    subgraph Models [Model entities]
        IL[InstanceList]
        JM[JobManager]
        AS[AccountStore]
        RS[RunningSessions]
        TH[ThemeState]
    end
    Library -. observe .-> IL
    TaskPanel -. observe .-> JM
    Console -. observe .-> RS
```

Separation: **model entities** (no `Render`) hold state; **views** (`impl Render`) only read models and dispatch actions. Models are created at startup and registered in a `Global`. In the current phase, mock data is isolated in `hermes-app`'s `mock` module, the only place to replace when wiring the domain crates.

```rust
// hermes-app (illustrative)
pub struct AppModels {
    pub instances: Entity<InstanceList>,
    pub jobs: Entity<JobManager>,
    pub accounts: Entity<AccountStore>,
    pub sessions: Entity<RunningSessions>,
}
impl gpui::Global for AppModels {}

pub struct Services {                 // Arcs of the domain services (Send + Sync)
    pub tokio: tokio::runtime::Handle,
    pub launcher: Arc<dyn Launcher>,
    pub platforms: Arc<PlatformRegistry>,
    pub store: Arc<Store>,
    // ...
}
impl gpui::Global for Services {}
```

Keyboard/menu actions use GPUI's `actions!`/key binding system (e.g. `hermes::LaunchSelected`, `hermes::NewInstance`).

### 3.4 Job system (long-running tasks)

Every long operation (install an instance, import a modpack, update mods, download Java, launch) is a **Job**.

```rust
// hermes-core (independent of GPUI)
pub struct JobId(u64);

pub enum JobKind { InstallInstance, ImportPack, UpdateContent, InstallJava, Launch, Refresh }

pub enum JobState {
    Queued,
    Running { stage: Stage, progress: Progress },   // Progress: fraction + bytes + items + ETA
    Retrying { attempt: u32, next_in: Duration, last_error: Message },
    Succeeded,
    Failed { error: Message, retryable: bool },     // localized by the UI (§3.7)
    Cancelled,
}

pub struct JobSpec {
    pub kind: JobKind,
    pub title: Message,                // Fluent id + args, e.g. installing "Fabulously Optimized"
    pub instance: Option<InstanceId>,  // for per-instance mutual exclusion
    pub class: ResourceClass,          // Network | Disk | Cpu | Launch
    pub retry: RetryPolicy,            // max_attempts, exponential backoff with jitter
}
```

**`JobManager`** (Entity in `hermes-app`):

- **Priority queue with resource classes.** Configurable limits per class (e.g. 2 heavy network jobs at the same time; individual downloads have their own semaphore in `hermes-net`). Jobs that touch the same instance are serialized (lock per `InstanceId`).
- **Execution.** The job body is a `Send` future that runs **on the tokio runtime** (section 4). For each job, the `JobManager` keeps a `Task<()>` created with `cx.spawn` that (1) awaits the result from the tokio side and (2) consumes the progress channel.
- **Progress.** The job receives an `Arc<dyn ProgressSink>` implemented on top of `tokio::sync::watch` (last value wins — ideal for progress bars) plus a bounded `mpsc` for discrete events (logs, stage changes). The GPUI side reads it **throttled (~20–30 Hz)** using `background_executor().timer(..)` and only then calls `this.update(cx, |m, cx| { ...; cx.notify(); })`. This way 10,000 asset files do not cause 10,000 re-renders.
- **Cancellation.** Each job has a `tokio_util::sync::CancellationToken`. Cancel = `token.cancel()`; domain code checks the token between steps and uses `tokio::select!` around I/O. As a safety net, dropping the `Task` on the GPUI side aborts the tokio task (same behavior as Zed's `gpui_tokio::Tokio::spawn`). Partial downloads stay as `.part` files for resuming.
- **Retry.** Only for errors classified as transient (`NetError::Timeout`, 5xx, 429 honoring `Retry-After`, connection reset). Exponential backoff with jitter (e.g. 1 s, 2 s, 4 s… capped at 60 s). Integrity errors (hash mismatch after N attempts with mirrors exhausted), 4xx and sandbox policy errors are **not** retried automatically; the user can ask to "Retry".
- **Tasks panel.** Compact indicator in the top bar (number of active jobs, aggregated progress) that expands into the `TaskPanel`: list with title, stage, bar, speed, ETA, Cancel/Retry/View log buttons; history of the last N jobs finished in the session. Notifications (gpui-component toast) on completion/failure when the panel is closed.

Typical flow:

```mermaid
sequenceDiagram
    participant V as View (GPUI, main thread)
    participant JM as JobManager (Entity)
    participant T as tokio runtime
    participant D as Domain (hermes-launch/net)
    V->>JM: enqueue(JobSpec, body)
    JM->>T: handle.spawn(body(progress_tx, cancel))
    JM->>JM: cx.spawn(async move |this, cx| progress loop)
    T->>D: resolve / download / verify
    D-->>T: progress_tx.send(...)  (watch)
    loop every ~40 ms
        JM->>JM: read watch, this.update(cx, ..), cx.notify()
    end
    T-->>JM: JoinHandle -> Result
    JM->>V: cx.emit(JobEvent::Finished) / notify
```

### 3.5 Instance console

- `RunningSessions` keeps one `InstanceConsole` per process: a ring buffer (e.g. 50,000 lines, configurable) of `LogLine { ts, level, thread, logger, text }`.
- Lines arrive from the sandbox through a channel; parsing (log4j XML or text, see 6.12) runs on tokio; the UI receives **batches** of lines.
- Rendering with gpui-component's virtualized list; level colors come from the theme (`log.error`, `log.warn`, `log.info`, `log.debug`, `log.fatal`), with level filter, search, "follow tail", copy and "upload log" (upload to mclo.gs **only** after explicit confirmation **[to be confirmed: choice of paste service]**).

### 3.6 Themes

`hermes-theme` defines semantic tokens (`bg`, `rail`, `surface`, `surface2`, `surface3`, `border`, `borderStrong`, `text`, `muted`, `subtle`, `accent*`, `success`/`warning`/`danger` (+ `Soft`), `overlay`; see `05-design-system.md`). Built-in themes: **Hermes (default, inspired by the Modrinth app)**, Light, Dracula, One Dark Pro, Darcula and Classic. User themes are **TOML** files in `<config>/themes/*.toml` (format in `05-design-system.md` §3): missing tokens are inherited from `base` and a WCAG contrast check runs on load. `hermes-theme` has no GPUI dependency: the `theme` module of `hermes-app` maps the tokens to a `Palette` of GPUI colors (`ActiveTheme` global) and to gpui-component's `Theme`, kept in a `Global` observed with `cx.observe_global`, so switching re-renders everything. Switching is instant, without a restart. The accent color chosen by the user overrides `accent*`.

### 3.7 Localization (i18n)

- **Policy:** everything in the repository is in English (identifiers, comments, docs, error `Display` strings, logs). The UI is localized with **Project Fluent** in `en-US` (default and fallback) and `pt-BR`.
- **Domain crates never build user-facing text.** They return typed errors/enums; when the user needs an explanation they implement `hermes_core::Localize` and return a `hermes_core::Message` (Fluent id + arguments). Technical `Display` strings stay in English for logs.
- **Resources:** each crate ships `crates/<crate>/locales/en-US/<crate>.ftl` and `crates/<crate>/locales/pt-BR/<crate>.ftl`; ids are kebab-case and prefixed with the crate area (`auth-`, `java-`, `instance-`, `store-`, `sandbox-`...). Both locales must define the same ids (checked by tests, including `every_id_exists_in_both_locales` in `hermes-app`).
- **Aggregation:** `hermes-app`'s `build.rs` scans `crates/*/locales/<locale>/*.ftl` and embeds every file; `I18n::message` resolves a `Message`. A missing id renders as the id itself and is logged at debug level.
- **Locale selection:** `GlobalConfig::language` (`None` = follow the OS, read with `sys-locale` and negotiated); Settings → Appearance → Language switches live and persists.
- Numbers, dates and durations are formatted per locale (`10,532 h` in en-US, `10.532 h` in pt-BR).

### 3.8 Custom title bar

The OS caption is removed and the top bar doubles as a **theme-aware title bar** (`ui::window_controls` in `hermes-app`):

- **Windows:** regions are tagged with `window_control_area(Drag | Min | Max | Close)` and GPUI answers `WM_NCHITTEST` accordingly, so dragging, double-click to maximize, Aero snap and the Windows 11 snap-layouts flyout are native; interactive children of the bar call `.occlude()` to stay clickable. Restoring a maximized window uses `ShowWindowAsync(SW_RESTORE)` (`windows-sys`). Resize borders and rounded corners are kept by the OS.
- **macOS:** native traffic lights; the rail leaves room for them.
- **Linux:** client-side decorations (`WindowDecorations::Client`); the bar moves the window with `start_window_move`.

Caption buttons are 46 px wide and use theme tokens (hover `surface2`, close hover `danger`), with Fluent tooltips. Details: `crates/hermes-app/README.md`.

### 3.9 Process lifecycle: closing the window, headless mode, system tray

Games run in a `KILL_ON_JOB_CLOSE` Job Object whose only handle belongs to the launcher process, and the virtual-drive leases of a session are kernel objects held by that process (`02-sandbox.md`). Quitting the process therefore kills every game. The window and the process have separate lifetimes (`hermes-app` `lifecycle`, `tray`, `single_instance`):

- **Close button, default.** The window closes. With no game running or being launched, the process quits as before. Otherwise it stays alive **headless** (no window; Job handles, drive leases and session pumps intact) and quits about 2 s after the last game exits. By then `hermes-launch` has recorded the play time, closed the session log and released the Job, the drives and the instance lock (the exit event is sent after that).
- **Close button, "Minimize to system tray on close"** (Settings → Behavior, `[behavior] close_to_tray`, default off, applied live). The window is hidden (`ShowWindow(SW_HIDE)`), not destroyed, so it comes back on the same route with the same bounds. Alt+F4 and the taskbar's "Close window" follow the same rule (`Window::on_window_should_close`). If the tray icon cannot be created, closing falls back to the default behaviour. Turning the setting off while the window is hidden shows it again.
- **Tray icon** (Windows: `tray-icon` + `muda`, MIT OR Apache-2.0). It is shown while the setting is on. Left click restores the window. Right click opens a native menu: *Open Hermes Client*; *Play* (instances, most recently played first, up to 10, then *More…* opens the library); *Account* (every account in the order set on the Accounts screen, with a check on the default account; choosing one makes it the default); *Stop <game>* for each running game; *Quit*. Playing with an offline profile launches offline under its name without the name dialog. The menu model (`tray::model`) is plain data, rebuilt when instances, accounts, sessions, jobs or the language change, and redrawn only when it differs. The icon's hidden window is created on the GPUI main thread, and GPUI's Win32 loop (`GetMessageW`/`DispatchMessageW` for every window of the thread) pumps its messages. The event handlers only push into a channel that a GPUI task drains, because the app may be borrowed inside a window procedure. The tooltip is "Hermes Client" plus one "Playing <game>" line per game. On macOS/Linux there is no tray yet, the setting is disabled and closing uses the default behaviour.
- **Quit** (tray). With games running it first asks in a native message box (on a helper thread, so the event loop keeps running). If confirmed, it cancels pending launches, stops the games, waits up to 15 s for their exit (play time recorded), then quits.
- **Single instance per data root** (Windows). The first launcher creates the named event `Local\HermesClient.activate.<sha256(data root)[..8]>` and waits on it in a thread. A later `hermes.exe` for the same root finds the event, signals it, calls `AllowSetForegroundWindow(ASFW_ANY)` and exits. The first launcher then shows its window: it un-hides it from the tray, or opens a new one when it runs headless. Separate data roots (`HERMES_DATA_DIR`) are independent launchers. Mock mode skips this.

---

## 4. Async runtime: tokio and the GPUI executors

### 4.1 The problem

- GPUI has its own executors: `ForegroundExecutor` (main thread, `!Send` futures) and `BackgroundExecutor` (platform dispatcher pool). **Neither provides the tokio reactor.**
- `reqwest` (and `hyper`, `tokio::fs`, `tokio::process`, `tokio::time`) must run inside a tokio runtime; running them on the `BackgroundExecutor` panics with "there is no reactor running".
- The ecosystem we need (reqwest, `tokio-util`, `async-compression`, processes with async stdout) is centered on tokio.

### 4.2 Decision

**Two executors, distinct roles:**

| Executor | Used for |
|---|---|
| **Multi-thread tokio** runtime (created in `hermes-app`'s `main`, stored as a `Global`) | All network, async file I/O, processes, domain timers, the whole body of Jobs. Domain crates only know tokio. |
| GPUI `ForegroundExecutor` (`cx.spawn`) | UI orchestration: awaiting results and applying them to entities. |
| GPUI `BackgroundExecutor` (`cx.background_spawn`) | Pure, short CPU work triggered by the UI that does not touch tokio (e.g. filtering/sorting a large list, local fuzzy search). Optional; when in doubt, use tokio `spawn_blocking`. |

Bridge: the pattern is exactly that of the `gpui_tokio` crate in the Zed repository (verified: `gpui_tokio::init(cx)` creates a multi-thread runtime and stores it in a global; `Tokio::spawn(cx, fut) -> Task<Result<R, JoinError>>` wraps the `JoinHandle` in a GPUI `Task` and **aborts the tokio task when the `Task` is dropped**; `Tokio::handle(cx)` returns the `Handle`). That crate **is not published on crates.io**. **Decision (implemented):** our own equivalent bridge, `hermes_app::rt` (`Tokio` global; `rt::spawn` / `rt::spawn_blocking` return a `gpui::Task`, and dropping it aborts the tokio task), so we do not couple to an internal Zed crate.

```rust
// hermes-app::rt (illustrative — same semantics as gpui_tokio)
pub struct Rt { runtime: tokio::runtime::Runtime }
impl gpui::Global for Rt {}

pub fn spawn<C: gpui::AppContext, F, R>(cx: &C, fut: F) -> gpui::Task<Result<R, JoinError>>
where F: Future<Output = R> + Send + 'static, R: Send + 'static;
// implementation: handle.spawn(fut); wrap the JoinHandle in a future that calls abort() on Drop;
// hand it to cx.background_spawn(..) to get a gpui::Task.
```

Use in a view:

```rust
// inside impl InstanceView (Context<Self>)
let task = rt::spawn(cx, services.launcher.prepare(req, sink, cancel));
self.pending = Some(cx.spawn(async move |this, cx| {
    let result = task.await;                 // does not block the UI
    this.update(cx, |view, cx| {             // WeakEntity::update -> Result
        view.apply(result);
        cx.notify();
    }).ok();
}));
// dropping self.pending (e.g. when the view closes) cancels the wait and aborts the tokio task
```

### 4.3 Rationale and discarded alternatives

- *Only GPUI executors + a non-tokio HTTP client* (e.g. `isahc`/`ureq` on threads): we would lose the tokio ecosystem and efficient streaming; `ureq` is blocking (it would consume one thread per download).
- *Only tokio, calling the UI through channels without `cx.spawn`*: GPUI requires entity mutations to happen on the main thread with an `App`; the idiomatic way back to it is `cx.spawn`/`AsyncApp`.
- *`block_on` on the main thread*: forbidden (it freezes the window). Lint rule: no `block_on` in `hermes-app` outside tests.
- Sizing: tokio with `worker_threads = min(num_cpus, 8)` and the default `max_blocking_threads`; hashing of large files via `spawn_blocking` or a dedicated `rayon` pool (avoid holding tokio workers). Synchronous APIs such as the OS keyring are called through `spawn_blocking`.

---

## 5. On-disk data layout

### 5.1 Root directories

`DataDirs` has three roots: `root` (heavy data: instances, libraries, assets, Java runtimes), `config` (lightweight configuration) and `cache`. They are resolved once at startup by `hermes_store::location::resolve` (`DataDirs::discover()` returns only the folders) and stay fixed for the life of the process; moving them ends with a restart.

**Default: folders next to the executable** — `<exe dir>/data`, `<exe dir>/config`, `<exe dir>/cache`, created on first run. The Windows installer installs per user into `%LOCALAPPDATA%\Programs\Hermes Client`, which is writable, so a normal install keeps everything in that folder; the portable zip behaves the same way. Development builds (`cargo run`) therefore use `target/debug/data`; tests always use temporary folders.

Resolution order (first match wins):

| # | Condition | Folders | Notes |
|---|---|---|---|
| 1 | `HERMES_DATA_DIR` is set | `DataDirs::at(<dir>)`: `<dir>`, `<dir>/config`, `<dir>/cache` | Tests, screenshots, power users. The location cannot be changed from the UI; the vault master key uses a separate keyring entry. |
| 2 | `<exe dir>/hermes.toml` exists and is valid | `exe-dir` → next to the executable; `system` → OS folders; `custom` → `<path>/data`, `<path>/config`, `<path>/cache` (relative paths are relative to the exe dir) | Written by the migration dialog and by *Settings → Downloads and storage → Folders*. An invalid file is ignored (logged). |
| 3 | `portable.txt` and `<exe dir>/data/config` exist, `<exe dir>/config` does not | `DataDirs::at(<exe dir>/data)` | Legacy portable layout (config and cache inside `data`), kept as is. |
| 4 | `<exe dir>/data` exists and the exe dir is writable | next to the executable | |
| 5 | The exe dir is writable | next to the executable | If the OS folders already hold data (any file under the data root, or `config.toml`), they **stay in use for this session** and a dialog offers to move them (job with progress) or to keep them (`location = "system"` in `hermes.toml`). |
| 6 | Otherwise (e.g. installed under `Program Files`) | OS folders | One-time notice; the marker is `<config>/.location-notice-shown`. A `custom` location that is unavailable (unplugged drive) also falls back here with a notice; a missing base is never recreated unless its parent exists. |

OS folders (`directories` crate, `ProjectDirs::from("", "", "HermesClient")`, `DataDirs::system()`):

| OS | `root` (data) | `config` | `cache` |
|---|---|---|---|
| Windows | `%LOCALAPPDATA%\HermesClient\data` | `%APPDATA%\HermesClient\config` (Roaming) | `%LOCALAPPDATA%\HermesClient\cache` |
| Linux | `$XDG_DATA_HOME/hermesclient` (default `~/.local/share/hermesclient`) | `$XDG_CONFIG_HOME/hermesclient` | `$XDG_CACHE_HOME/hermesclient` |
| macOS | `~/Library/Application Support/<bundle id>` | same | `~/Library/Caches/<bundle id>` |

Paths follow the `directories` crate conventions for `data_local_dir`, `config_dir` and `cache_dir` (on Windows it appends `\data`, `\config` and `\cache`) **[to be confirmed: exact macOS folder name produced with an empty qualifier/organization; final qualifier/organization]**. Heavy data never goes to Roaming `%APPDATA%` (domain profiles synchronize it).

**Bootstrap file** (`<exe dir>/hermes.toml`, ≤ 64 KiB, unknown keys ignored):

```toml
schema_version = 1
location = "custom"          # "exe-dir" | "system" | "custom"
path = 'D:\Games\Hermes'     # only for "custom"
```

**Moving the data** (`hermes_store::location::{plan_move, execute_move}`, driven by `hermes-app` `services::data_location` as a job): refused while a game runs or another job is active (the dialog is modal). The plan rejects a destination that is not empty, not writable, or nested with a source, and measures the bytes/files. Before moving, the sandbox state bound to the old paths is released: stale virtual drive mappings of the old root (`VirtualDrive::cleanup_stale`) and every instance's ACL ledger (`revoke_ledger`); the next launch grants the new paths again (idempotent), and grants that could not be revoked are rebased to the new paths. Each folder is renamed (same volume, instant) or copied with progress; any failure or cancellation undoes everything. Then `hermes.toml` is written, the copied sources are deleted (files in use are reported, not fatal) and Hermes restarts. Hard links between the CAS and instances become separate copies when moving across volumes.

The updater and the uninstaller never delete these folders (`docs/06-release.md`). `DataDirs::ensure()` creates the base folders idempotently.

#### 5.1.1 Sandboxed sessions: the virtual drive (Windows)

Inside an AppContainer, `Path.toRealPath()` fails because the JDK calls `FindFirstFile` on every ancestor directory, and the container cannot list `C:\` or `C:\Users\<user>`. Fabric Loader and many mods call `toRealPath()`, and **JDK 24+ cannot even load `java.security`**, breaking TLS, `SecureRandom` and temporary files. Measurements: `crates/hermes-sandbox/README.md`.

**Decision (option A):** during game sessions the Hermes data root (managed runtimes, instances, shared libraries/assets) is exposed through a **virtual drive** — a per-logon-session drive letter (`DefineDosDeviceW`, the mechanism behind `subst`, no admin rights; letters tried from `Z:` downwards) whose root is the data root, a folder Hermes owns and on which it grants the container SID *list* rights. Every path given to the JVM (`java.home`, classpath, `--gameDir`, `java.io.tmpdir`, `user.home`) is expressed on that drive, so canonicalization only walks folders the container may list. The mapping exists only while sessions run (reference-counted guards; stale mappings left by a crash are removed at startup). Because a junction into `Program Files` fails the final path lookup, **Hermes-managed Java runtimes** (installed under `<root>/java/`) are the default; system-installed JVMs are a fallback. Verified with JDK 25 from a runtime copy under a `subst` drive; implementation in progress in `hermes-sandbox` (`VirtualDrive`, `DriveMapping`). Full design, trade-offs (a visible drive letter) and alternatives: [`02-sandbox.md`](02-sandbox.md) §2.8.

### 5.2 Structure

```text
<root>/                          # DataDirs::root
├── accounts.json                # account metadata (no tokens!)
├── secrets.vault                # encrypted secret vault (§8.4)
├── groups.toml                  # groups/categories and their order
├── instances/
│   └── <instance-id>/           # id = stable slug + short suffix (e.g. "fabulously-optimized-7f3k")
│       ├── instance.toml        # declarative description of the instance
│       ├── hermes.lock          # content lockfile (resolved hashes)
│       ├── icon.png             # own icon (optional)
│       ├── sandbox.toml         # instance sandbox policy (see 02-sandbox.md)
│       ├── natives/             # extracted per launch (disposable)
│       ├── logs/                # launcher logs for this instance (latest-launch.log)
│       └── .minecraft/          # gameDir: mods/, config/, saves/, resourcepacks/, shaderpacks/, options.txt...
├── meta/                        # metadata cache (version_manifest_v2.json, version JSONs, loaders), per source
│   ├── mojang/
│   ├── fabric/  quilt/  forge/  neoforge/
│   └── index.json               # timestamps/ETags
├── libraries/                   # Maven layout: group/artifact/version/artifact-version[-classifier].jar
├── assets/
│   ├── indexes/<id>.json
│   ├── objects/<first 2 hex>/<sha1>
│   ├── virtual/legacy/...       # for asset indexes with "virtual": true
│   ├── skins/<2 hex>/<hash>     # skins and capes cached by the game itself (the only part it may write)
│   └── log_configs/client-1.12.xml ...
├── versions/<id>/<id>.jar       # client.jar per version (and processed loader jars)
├── java/                        # managed runtimes: <vendor>-<major>-<os>-<arch>/
├── store/                       # CAS for mod/pack content: sha256/<2>/<hash>
├── quarantine/                  # files that failed hash verification (§6.7)
├── icons/                       # reusable custom icons
└── logs/                        # launcher logs (rotated)

<config>/                        # DataDirs::config
├── config.toml                  # global configuration (schema_version; GlobalConfig)
└── themes/                      # user themes (*.toml)

<cache>/                         # DataDirs::cache
└── http/                        # HTTP cache (body + metadata), thumbnails, search responses
```

### 5.3 Sharing and deduplication

- `libraries/`, `assets/`, `versions/` and `java/` are **shared** between instances and read-only for the game (the sandbox only grants read access).
- Instance content (mods, resource packs, shaders) is stored in the hash-addressed `store/` (`hermes_store::Cas`) and **materialized** into `.minecraft/mods/` by:
  1. *reflink* (copy-on-write) when the file system supports it (APFS, Btrfs, XFS, ReFS);
  2. otherwise a **hardlink** (same volume; NTFS, ext4) — caution: a game/mod that rewrites the file in place would change the original; that is why the sandbox mounts `mods/` read-only when possible **[to be confirmed with the sandbox document]**;
  3. otherwise a copy.
- Garbage collection of `store/` by reference counting rebuilt from the `hermes.lock` files (manual "Free up space" job + optional automatic run).

### 5.4 `instance.toml` (example)

```toml
schema_version = 1

[instance]
id = "fabulously-optimized-7f3k"
name = "Fabulously Optimized"
group = "modpacks"                # group id in groups.toml
icon = "icon.png"                 # or "builtin:grass", or "icons/<file>"
created = 2026-12-07T15:20:00Z
last_played = 2026-12-07T18:02:11Z
total_play_seconds = 5231
notes = ""

[game]
version = "1.21.1"                # id from version_manifest_v2
version_sha1 = "…"                # sha1 of the pinned version JSON (reproducibility)

[loader]
kind = "fabric"                   # vanilla | fabric | quilt | forge | neoforge | legacy-forge
version = "0.16.10"

[java]
mode = "managed"                  # managed | auto | path (managed is the default, see §5.1.1)
major = 21                        # derived from javaVersion.majorVersion; optional override
path = ""                         # used if mode = "path"
min_memory_mb = 1024
max_memory_mb = 4096
extra_jvm_args = ["-XX:+UseZGC"]

[window]
width = 1280
height = 720
fullscreen = false

[launch]
pre_launch_command = ""           # runs INSIDE the sandbox; disabled by default
wrapper_command = ""              # e.g. gamemoderun (Linux); subject to the policy
env = {}

[source]                          # where the instance came from (for updates)
platform = "modrinth"             # modrinth | curseforge | technic | ftb | ftb-legacy | local
project_id = "1KVo5zza"
version_id = "…"

[sandbox]
profile = "balanced"              # strict | balanced | off (see sandbox.toml / global profiles)
```

`hermes.lock` (generated, not edited by hand) lists every content item: `path`, `sha1`, `sha512`/`sha256`, `size`, origin (`modrinth:<version_id>`, `curseforge:<project>/<file>`, `url`, `local`), `env` (client/server) and whether it is enabled (disabled files get the `.disabled` suffix, the same convention Prism uses).

### 5.5 Groups/categories and icons

`groups.toml`:

```toml
schema_version = 1
[[group]]
id = "modpacks"
name = "Modpacks"
collapsed = false
order = 0
[[group]]
id = "legacy"
name = "Old versions"
order = 1
```

- An instance belongs to at most one group (Prism's model); "no group" is implicit. Multiple tags remain an open decision (10.2).
- Icons: built-in (SVG/PNG embedded in the binary through GPUI's `AssetSource`), per instance (`icon.png`) or shared (`icons/`). Icons of downloaded modpacks are saved on install, resized (crate `image`) to 128×128/256×256 and cached; the instance icon picker (screen 15) offers modpack, built-in and user icons plus a file picker (`hermes_instance::IconLibrary`). Accepted formats: PNG, JPEG, WebP; SVG only for built-in icons (to avoid parsing untrusted SVG).

---

## 6. Launch pipeline

Overview (each box is a `Stage` reported to the `ProgressSink`):

```mermaid
flowchart TD
    A[1. Load instance.toml + lock] --> B[2. Resolve version JSON<br/>piston-meta]
    B --> C[3. Apply loader profile<br/>inheritsFrom / merge]
    C --> D[4. Evaluate rules<br/>OS, architecture, features]
    D --> E[5. Select Java]
    E --> F[6. Plan downloads:<br/>client.jar, libraries, natives,<br/>asset index + objects, log config]
    F --> G[7. Download and verify SHA-1]
    G --> H[8. Natives: extract]
    H --> I[9. Assets: legacy / virtual / resources]
    I --> J[10. Classpath]
    J --> K[11. Authentication: valid token or offline]
    K --> L[12. Argument substitution]
    L --> M[13. Immutable LaunchPlan]
    M --> N[14. hermes-sandbox: confined spawn]
    N --> O[15. Log capture and parsing]
```

### 6.1 Resolving the version JSON

- Manifest: `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` (verified; fields `latest.release`, `latest.snapshot`, `versions[]` with `id`, `type`, `url`, `time`, `releaseTime`, `sha1`, `complianceLevel`). In 2026 release ids follow the new year-based scheme (e.g. `26.3`, snapshots `26.4-rc-2`), coexisting with `1.x`, `b1.x`, `a1.x`, `rd-*` etc. **The launcher must not infer anything from the id format**; use `type` (`release`, `snapshot`, `old_beta`, `old_alpha`) and `releaseTime` for ordering.
- The version JSON is downloaded from `versions[].url` and verified against `versions[].sha1`. Cached in `meta/mojang/versions/<id>.json`.
- Relevant fields of the version JSON (verified on `26.3`, `1.20.1`, `1.12.2`, `1.6.4`, `b1.7.3`):
  - `id`, `type`, `mainClass`, `minimumLauncherVersion`, `releaseTime`, `complianceLevel` (absent in old versions, e.g. 1.6.4);
  - `assetIndex { id, sha1, size, totalSize, url }` and `assets` (index id);
  - `downloads { client, server, client_mappings?, server_mappings?, windows_server? }` — `26.3` has no `client_mappings` (the game is shipped without obfuscation **[to be confirmed: official policy]**);
  - `javaVersion { component, majorVersion }` — e.g. `jre-legacy`/8 (1.12.2, b1.7.3), `java-runtime-gamma`/17 (1.20.1), `java-runtime-epsilon`/25 (26.3). **Absent in 1.6.4** → default Java 8;
  - `libraries[]` (6.3), `logging.client` (6.9);
  - arguments: `minecraftArguments` (a string, versions up to and including 1.12.2) **or** `arguments { game[], jvm[] }` (from 17w43a/1.13 on).

### 6.2 `inheritsFrom` inheritance (loaders)

Loader profiles are partial version JSONs with `inheritsFrom` pointing to the base version. Verified example (Fabric): `GET https://meta.fabricmc.net/v2/versions/loader/1.20.1/0.16.10/profile/json` returns `id: "fabric-loader-0.16.10-1.20.1"`, `inheritsFrom: "1.20.1"`, `mainClass: "net.fabricmc.loader.impl.launch.knot.KnotClient"`, additional `arguments.jvm` and `libraries` with `name` + Maven repository `url` (no `downloads`).

Sources per loader:

| Loader | Version list | Profile | Notes |
|---|---|---|---|
| Fabric | `https://meta.fabricmc.net/v2/versions/loader/<game>` | `.../loader/<game>/<loader>/profile/json` | Libraries without SHA-1 in the profile: fetch `<artifact>.jar.sha1` from Maven or pin it in the lock after the first download |
| Quilt | `https://meta.quiltmc.org/v3/versions/loader/<game>` | `.../loader/<game>/<loader>/profile/json` **[to be confirmed: profile path]** | Same as Fabric |
| Forge (1.13+) | `https://files.minecraftforge.net/net/minecraftforge/forge/maven-metadata.json`, `promotions_slim.json` | Installer (`install_profile.json` + `version.json` inside the jar) | Requires running the installer **processors** (Java) to produce the patched client — runs **inside the sandbox** with networking disabled |
| Legacy Forge (≤1.12.2) | same | `version.json` in the installer/universal jar; very old (<1.6) = jar mod | Special cases; use launchwrapper + tweakers |
| NeoForge | `https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge` (verified) | Installer, same processor model as modern Forge | 1.20.1 uses the `net.neoforged:forge` artifact **[to be confirmed]** |

`hermes-meta` currently implements the version lists from these upstream APIs; installing Forge/NeoForge (processors) is a TODO. Strategic alternative: consume Prism's preprocessed meta (`https://meta.prismlauncher.org/v1/`, verified online), which already normalizes Forge/NeoForge/LWJGL and fixes natives for ARM. Not adopted: it would require authorization and couple us to another launcher's infrastructure (see decision 10.2).

**Merge algorithm** (child = loader, parent = vanilla; applied recursively, with cycle detection and a maximum depth):

1. `mainClass`, `type`, `assets`/`assetIndex`, `javaVersion`, `logging`: the child's value if present, otherwise the parent's.
2. `minecraftArguments`: the child's **replaces** the parent's (legacy Forge repeats the whole string with `--tweakClass`).
3. `arguments.game` and `arguments.jvm`: **concatenation** parent + child.
4. `libraries`: child first, then parent, **deduplicated by `group:artifact[:classifier]`** with the child taking precedence (avoids two versions of ASM/Guava on the classpath).
5. `downloads.client`: from the parent, unless the child provides its own jar (processed Forge).

The result is a normalized `ResolvedVersion`, serialized to `meta/resolved/<instance-id>.json` with a hash of the inputs — if nothing changed, the step is skipped on the next launch.

### 6.3 Library rules (OS/architecture/features)

Each entry in `libraries[]` and each conditional argument may have `rules: [{ action: "allow"|"disallow", os?: { name?, version?, arch? }, features?: {..} }]`.

- Semantics (same as the official launcher): no `rules` → allowed. With rules: start **denied**; walk them in order; each rule that **matches** sets the result to its `action`; the last match wins.
- `os.name`: `windows`, `osx`, `linux`. `os.arch`: e.g. `x86`; `os.version`: a **regex** over the OS version (example seen in b1.7.3: `^10\\.5\\.\\d$` for `osx`).
- `features` (only in `arguments`): `is_demo_user`, `has_custom_resolution`, `has_quick_plays_support`, `is_quick_play_singleplayer`, `is_quick_play_multiplayer`, `is_quick_play_realms` (seen in 26.3).
- Architecture: Mojang publishes natives such as `natives-macos-arm64` in recent versions (e.g. `org.lwjgl:lwjgl-glfw:3.3.1:natives-macos-arm64` in 1.20.1), but **old versions have no ARM64 natives** (macOS Apple Silicon, Linux aarch64, Windows on ARM). Strategy: a table of LWJGL *overrides* per version/architecture in `hermes-meta` (as Prism does in its meta) **[to be defined: source — see 10.2]**.

### 6.4 Natives (LWJGL 2 vs LWJGL 3)

Three formats coexist:

1. **Classic format (LWJGL 2 and LWJGL 3 up to ~1.18):** the library has `natives: { windows: "natives-windows", osx: "natives-osx", linux: "natives-linux" }` (with `${arch}` in some cases, e.g. `natives-windows-${arch}` → `32`/`64`), the real jar is in `downloads.classifiers[<classifier>]` and there is `extract: { exclude: ["META-INF/"] }`. Verified on b1.7.3/1.12.2 (`org.lwjgl.lwjgl:lwjgl-platform:2.9.x`, `net.java.jinput:jinput-platform:2.0.5`).
2. **New format (~1.19+):** each native is its own entry with the classifier in the `name` (e.g. `org.lwjgl:lwjgl-glfw:3.3.1:natives-windows`) and per-OS/arch `rules`, in `downloads.artifact`. It goes on the classpath; LWJGL 3 extracts it by itself into `-Dorg.lwjgl.system.SharedLibraryExtractPath=${natives_directory}`.
3. **26.x:** the JVM arguments point to subdirectories (`${natives_directory}/java`, `/jna`, `/lwjgl`, `/netty`) — verified on 26.3.

Procedure: the per-instance `natives/` is **recreated on every launch** (or validated by a manifest hash); format-1 jars are extracted honoring `extract.exclude`, **with zip-slip protection**, ignoring entries outside the root and symlinks. For format 2, extraction is also done (this improves compatibility with the sandbox, which may deny writes to `/tmp`), and the jars stay on the classpath. The subdirectories required by the arguments are created before the spawn.

### 6.5 Asset index (including legacy/virtual/resources)

- Index: `assetIndex.url` (SHA-1 in `assetIndex.sha1`) → `assets/indexes/<id>.json`, format `{ "objects": { "<logical path>": { "hash": "<sha1>", "size": N } }, "virtual"?: bool, "map_to_resources"?: bool }`.
- Objects: `https://resources.download.minecraft.net/<hash[0..2]>/<hash>` → `assets/objects/<hash[0..2]>/<hash>`, SHA-1 verification = file name.
- Cases (verified):

| Index | Example | Flag | Launcher action | `${game_assets}` / `${assets_root}` |
|---|---|---|---|---|
| `pre-1.6` | b1.7.3, alphas | `map_to_resources: true` | Copy/link objects into `<gameDir>/resources/<logical path>` | `--assetsDir ${game_assets}` points to `resources` **[to be confirmed: exact target vs. `assets/virtual/pre-1.6`; Prism uses `resources/` in the gameDir]** |
| `legacy` | 1.6.x–1.7.2 | `virtual: true` | Materialize into `assets/virtual/legacy/<logical path>` | `${game_assets}` = that virtual directory |
| modern | 1.7.10 onwards (`1.7.10`, `1.12`, `5`, `34`…) | none | Use `objects/` directly | `${assets_root}` = `assets/`, `${assets_index_name}` = id |

For very old alpha/beta versions, sounds and skins came from defunct legacy servers; fixing that requires *proxies/patches* (e.g. "legacy fixes" Java agents used by the community) **[to be confirmed: approach and license; outside the MVP]**.

### 6.6 Java selection

- Requirement: `javaVersion.majorVersion` of the `ResolvedVersion` (default 8 when absent). Loaders may impose a higher minimum.
- Order: instance override → compatible **Hermes-managed runtime** in `java/` (the default, because it works inside the sandbox through the virtual drive, §5.1.1) → JVMs detected on the system (validated by reading the JDK's `release` file, preferable because it does not execute a binary, or by running `java -XshowSettings:properties -version` **inside a restricted sandbox**) → offer an installation.
- Installation: Mojang runtimes via `https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json` (responds 200; components `jre-legacy`, `java-runtime-gamma`, `java-runtime-epsilon`…; per-file manifest with SHA-1) or Adoptium (`https://api.adoptium.net/v3/...` **[to be confirmed: final endpoint]**). For architectures without a Mojang runtime (e.g. Linux aarch64), use Adoptium/Azul.
- Details: [`04-java-and-instances.md`](04-java-and-instances.md).

### 6.7 SHA-1 verification and integrity

- Everything that has a SHA-1 in the manifest is verified **on download** and **revalidated cheaply before launch**: compare the `size` + mtime recorded in an index (`meta/verified.db` or JSON); a full rehash only on mismatch or on a manual "Verify files".
- Hash mismatch on an existing file → move it to quarantine (`<root>/quarantine/`) and download again; never overwrite silently without logging.
- Loader libraries without a published hash: TOFU (trust on first use) with the hash pinned in `hermes.lock` and a warning in the UI; prefer Maven's `.sha1`/`.sha256` when present.

### 6.8 Classpath

Order: resolved libraries (already filtered by rules and deduplicated, in `ResolvedVersion` order) followed by `client.jar` (`versions/<id>/<id>.jar`), except when the loader requires the game jar outside the classpath (modern Forge with `-p`/module path, through the profile's own arguments). Separator `;` on Windows, `:` elsewhere (`${classpath_separator}`). Absolute paths (on Windows, under the virtual drive when sandboxed, §5.1.1); on Windows, if the command line exceeds the limit (~32,767 characters), use an **argfile** `@<file>` (supported by the JVM from Java 9; for Java 8, use a short libraries directory or `-cp` via the `CLASSPATH` variable) **[to be confirmed: strategy for Java 8]**. `hermes-sandbox` rejects plans whose command line exceeds the limit (`CommandLineTooLong`).

### 6.9 log4j: configuration and security patch (Log4Shell, CVE-2021-44228)

- The version JSON has `logging.client = { argument: "-Dlog4j.configurationFile=${path}", file: { id, sha1, size, url }, type: "log4j2-xml" }` (e.g. `client-1.12.xml` in 1.12.2 and 1.20.1; `client-1.21.2.xml` in 26.3). The file is downloaded to `assets/log_configs/`, verified by SHA-1, and `${path}` is substituted.
- Mojang updated these files in the manifests after Log4Shell; even so, Hermes applies **defense in depth**:
  - Versions 1.7–1.18 (vulnerable log4j 2, `log4j-core` < 2.17.1 on the classpath): always use the config from the current manifest **and** add `-Dlog4j2.formatMsgNoLookups=true` (effective on log4j ≥ 2.10); for log4j < 2.10 (1.7–1.11), Mojang's config removes lookups in `%msg` (`%msg{nolookups}`) **[to be confirmed: exact version → file mapping]**.
  - Optional (recommended): replace `org.apache.logging.log4j:log4j-core/api` with 2.17.1+ when compatible (Prism does this in its meta) — decision 10.2.
  - Versions < 1.7 do not use log4j 2.
- In addition, the sandbox blocks outbound connections to arbitrary LDAP/RMI by default (see `02-sandbox.md`).

### 6.10 Argument substitution

Old format (`minecraftArguments`, up to 1.12.2) — a single string split on spaces. Verified examples:

- b1.7.3: `${auth_player_name} ${auth_session} --gameDir ${game_directory} --assetsDir ${game_assets}` (mainClass `net.minecraft.launchwrapper.Launch`)
- 1.6.4: `--username ${auth_player_name} --session ${auth_session} --version ${version_name} --gameDir ${game_directory} --assetsDir ${game_assets}`
- 1.12.2: `--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} --assetsDir ${assets_root} --assetIndex ${assets_index_name} --uuid ${auth_uuid} --accessToken ${auth_access_token} --userType ${user_type} --versionType ${version_type}`

In the old format **there are no JVM arguments in the JSON**; the launcher provides: `-Djava.library.path=${natives_directory}`, `-cp ${classpath}`, memory, `-Dminecraft.launcher.brand/version`, and on macOS `-XstartOnFirstThread` (LWJGL 3) — not for LWJGL 2 **[to be confirmed]**.

New format (`arguments.game[]`, `arguments.jvm[]`): each item is a string or `{ rules, value: string | string[] }`. Evaluate the rules (6.3) with the session's set of *features* and then substitute.

Supported placeholders (canonical table of `hermes-launch`):

| Placeholder | Value |
|---|---|
| `${auth_player_name}` | profile name |
| `${auth_uuid}` | profile UUID (without hyphens) |
| `${auth_access_token}` | Minecraft token (offline: an inert value, e.g. `0`) |
| `${auth_session}` | legacy: `token:<access_token>:<uuid>` (offline: `-`) **[to be confirmed: offline format]** |
| `${auth_xuid}`, `${clientid}` | Xbox XUID and client id (empty/inert when offline) |
| `${user_type}` | `msa` (Microsoft) / `legacy` or `mojang` (offline) **[to be confirmed: offline value]** |
| `${user_properties}` | `{}` (versions ~1.7–1.12 with twitch) |
| `${version_name}` | id of the resolved version |
| `${version_type}` | `type` from the JSON or the launcher name |
| `${game_directory}` | `<instance>/.minecraft` |
| `${assets_root}`, `${assets_index_name}`, `${game_assets}` | see 6.5 |
| `${natives_directory}` | `<instance>/natives` |
| `${library_directory}`, `${classpath}`, `${classpath_separator}` | see 6.8 |
| `${launcher_name}`, `${launcher_version}` | `hermes-client`, version |
| `${resolution_width}`, `${resolution_height}` | if `has_custom_resolution` |
| `${quickPlayPath}`, `${quickPlaySingleplayer}`, `${quickPlayMultiplayer}`, `${quickPlayRealms}` | Quick Play (1.20+) |
| `${path}` | log4j config (inside `logging.client.argument`) |

Unknown placeholder → kept literally with a *warning* in the log (conservative behavior). **Tokens never appear in logs**: the `LaunchPlan` marks sensitive arguments (`Arg::Secret(SecretString)`), whose `Debug`/`Display` mask the value; `LaunchPlan::display_command()` is what gets logged.

### 6.11 `LaunchPlan` and the handoff to the sandbox

```rust
pub struct LaunchPlan {
    pub instance: InstanceId,
    pub java: PathBuf,
    pub jvm_args: Vec<Arg>,           // Arg = Plain(String) | Secret(SecretString)
    pub main_class: String,
    pub game_args: Vec<Arg>,
    pub cwd: PathBuf,                 // gameDir
    pub env: BTreeMap<String, String>,// minimal; never inherits the whole environment
    pub fs: FsGrants,                 // derived from the layout (section 5)
    pub network: NetworkIntent,       // e.g. Mojang/Microsoft + the user's servers (defined by the policy)
    pub log_format: LogFormat,        // Log4jXml | PlainText
}

pub struct FsGrants {
    pub read_only: Vec<PathBuf>,      // java/, libraries/, assets/, versions/, natives/
    pub read_write: Vec<PathBuf>,     // <instance>/.minecraft
}
```

The `LaunchPlan` is **immutable and serializable** (for debugging: "Export launch command" with secrets masked). `hermes-sandbox` combines the `LaunchPlan` with the instance's `SandboxPolicy` and creates the process; the launcher does **not** open files or sockets on the game's behalf. On Windows, the environment must include `LOCALAPPDATA` (inside the instance) and `-Djava.io.tmpdir` must be set explicitly, because Windows rewrites `TEMP`/`TMP` for AppContainers (findings in `crates/hermes-sandbox/README.md`).

### 6.12 Log capture

- stdout/stderr read asynchronously (pipes handed over by the sandbox).
- With Mojang's log4j config, the console is emitted as **log4j event XML** (`<log4j:Event logger=".." timestamp=".." level="INFO" thread=".."><log4j:Message><![CDATA[..]]></log4j:Message></log4j:Event>`), which allows the level to be extracted reliably. Tolerant incremental parser (events may be split across reads; non-XML lines from mods that write directly to `System.out` become a `LogLine` with a heuristically inferred level: `[ERROR]`, `Exception`, `at ...`).
- Versions without log4j (≤1.6): plain text, heuristics.
- Output: (1) `ConsoleView` (level colors from the theme), (2) a rotated `instances/<id>/logs/launch-<timestamp>.log` file, (3) crash detection: exit code ≠ 0 + a new file in `.minecraft/crash-reports/` → dialog with a summary and an "Open report" action.
- Secrets: a redaction filter is applied to lines before displaying/writing them (the access token, if some mod prints it).

---

## 7. Downloads

### 7.1 Model

```rust
pub struct DownloadRequest {
    pub urls: Vec<Url>,              // primary + mirrors, in order of preference
    pub dest: PathBuf,
    pub expected: Option<Hash>,      // Sha1 | Sha256 | Sha512
    pub size: Option<u64>,
    pub priority: Priority,
}
pub trait Downloader {
    async fn fetch_all(&self, reqs: Vec<DownloadRequest>, progress: Arc<dyn ProgressSink>,
                       cancel: CancellationToken) -> Result<Report, NetError>;
}
```

### 7.2 Behavior

- **Bounded parallelism:** global semaphore (default 16, configurable via `GlobalConfig.downloads`) + per-host limit (e.g. 8 for `resources.download.minecraft.net`, lower for rate-limited APIs such as CurseForge/Modrinth). HTTP/2 multiplexes on the same host.
- **Small files (assets):** thousands of objects of a few KB — the bottleneck is latency; streaming pipeline, never buffering a whole file in memory.
- **Safe writes:** download to `<dest>.part`, compute the hash *while streaming*, `fsync`, atomic `rename` to `dest`. Never leave a partially written final file.
- **Resume:** if `.part` exists and the server announced `Accept-Ranges: bytes`, request `Range: bytes=<n>-` with `If-Range: <ETag>`; if the response is 200 (not 206), start over. The hasher state does not survive the process → when resuming, rehash the existing prefix (cheap compared to the download). Files < 1 MiB do not use resume.
- **Verification:** hash mismatch → delete `.part`, try the next mirror; all exhausted → integrity error (not retried automatically).
- **Mirrors:** configurable list per type (e.g. BMCLAPI for users in China **[to be confirmed: terms of use]**). The hash from the official manifest is the source of truth: a mirror only serves bytes.
- **Transient retry:** connection timeout (10 s) and idle read timeout (30 s), 3 attempts with backoff; `429` honors `Retry-After`.
- **Identifiable User-Agent:** `HermesClient/<version> (+<project url>)` — required by Modrinth.
- **TLS:** `rustls` (reqwest's `rustls-tls` feature, as configured in the workspace today). Planned: system certificates (`rustls-platform-verifier`) to work behind corporate TLS-inspecting proxies, and HTTP/SOCKS proxy support through settings and environment variables.

### 7.3 HTTP cache

- For **API/metadata** responses (manifest, loader profiles, searches): cache in `<cache>/http/` with metadata `{ url, etag, last_modified, fetched_at, max_age }`. Conditional revalidation with `If-None-Match`/`If-Modified-Since`; `304` reuses the body. Policy honoring `Cache-Control` (crate `http-cache-semantics` or a simple implementation) with our own minimum TTL (e.g. manifest 10 min) to work offline.
- **Offline:** if the network fails, serve the last copy marked "outdated"; the UI shows its date.
- For **immutable hash-addressed artifacts** (libraries, assets, mods with a hash): no HTTP cache — the verified file on disk is the cache.

---

## 8. Persistence of settings and secrets

### 8.1 Formats

| File | Format | Reason |
|---|---|---|
| `config.toml`, `instance.toml`, `groups.toml`, `sandbox.toml`, user themes | TOML | Human-editable, comments (preserved with `toml_edit` when saving from the UI **[to be confirmed: not implemented yet]**) |
| `accounts.json`, `hermes.lock`, meta caches, `resolved/*.json` | JSON | Machine-generated; the external formats are already JSON |
| `secrets.vault` | Binary, encrypted (§8.4) | Secrets |
| Large indexes (local search, verified hashes) | SQLite (`rusqlite`) **or** JSON **[decision 10.2]** | Queries and incremental updates |

### 8.2 Atomic writes and concurrency

- `hermes_store::write_atomic`: write to a temporary file in the same directory → `fsync` → `rename` (on Windows, `MoveFileEx` with `MOVEFILE_REPLACE_EXISTING` through the standard library) → directory `fsync` (Unix). A half-written file is never left behind.
- Single-process lock: a `<root>/.lock` file (crate `fs4`/`fd-lock`); a second launcher instance sends its action (e.g. open a `hermes://` URL) to the first through local IPC and exits **[to be confirmed: IPC mechanism]**. Per-instance running locks already exist in `hermes-instance` (`InstanceLock`, `is_running`).
- External edit detection: `notify` watches `instances/` to reflect changes the user makes in the file explorer.

### 8.3 Versioned migrations

- Every persisted file has a `schema_version` (integer).
- `hermes-store` (`migrate` module) keeps a chain `migrate_v1_to_v2`, `v2_to_v3`… operating on `toml::Value`/`serde_json::Value` (not on the current structs, which change).
- Before migrating: backup `instance.toml.bak-v1`. Migrations are idempotent and tested with fixtures of every historical version.
- A file with a `schema_version` **higher** than supported (app downgrade) → open read-only and warn; never rewrite it.
- External importers (Prism/MultiMC instances `instance.cfg` + `mmc-pack.json`, profiles of the official launcher, CurseForge app) are separate "source migrations", implemented from the public file formats only.

### 8.4 Secrets

Implemented in `hermes_store::secrets`:

- **`VaultStore` (default for tokens):** a `<root>/secrets.vault` file encrypted with **XChaCha20-Poly1305** (format `MAGIC | version | nonce(24) | ciphertext of a JSON {key: value} map`). Only the **256-bit master key** lives in the OS keyring (service `HermesClient`, entry `vault-master-key`). This sidesteps the **Windows Credential Manager limit** (the generic credential blob is limited to ~2560 bytes, `CRED_MAX_CREDENTIAL_BLOB_SIZE = 5*512`, while refresh + access tokens can exceed it) and keeps a single keyring entry regardless of the number of accounts.
- **`KeyringStore`:** one OS keyring entry per key, crate **`keyring`** (Windows Credential Manager, macOS Keychain, Linux Secret Service (GNOME Keyring/KWallet) with a keyutils fallback). Only for small values — it holds the vault key.
- **`MemorySecretStore`:** in-memory, for tests.
- **What goes in the vault:** the Microsoft refresh token and the **Minecraft session (access) token** with its expiry (`hermes-auth` stores both through its `TokenStore` trait; `hermes-app` backs it with the `VaultStore` when the accounts screen is wired — today the app still runs on mock data), plus any user-provided secret.
- `accounts.json` stores only: internal id, type, name, UUID, cached skin URL — never tokens.
- If the vault is corrupted or its key is missing (`VaultCorrupt`, `VaultKeyMissing`), the user is told the saved logins were lost (`store-secret-vault-lost`) and `VaultStore::reset` starts over; accounts must sign in again.
- Linux without a Secret Service (headless, some WMs): offer a password-protected vault key or "don't remember login"; never silently fall back to plain text **[to be confirmed: not implemented yet]**.
- Secrets in memory use `hermes_core::SecretString` (`Debug`/`Display`/`Serialize` always masked; `expose()` only at the point of use) and `zeroize` for key material. Secret values never appear in errors or logs.
- The keyring is synchronous: async code calls it through `spawn_blocking`.

### 8.5 Application credentials (`.env`)

Online features need credentials that belong to **Hermes' own** application registrations. They are never committed: they are read from the environment or from a `.env` file (git-ignored; loaded by `hermes-app` with `dotenvy`, next to the executable or in the working directory). `.env.template` lists them:

| Variable | Purpose |
|---|---|
| `HERMES_MSA_CLIENT_ID` | Microsoft Entra ID application (client) ID, approved by Mojang for the Minecraft Services API. Without it, Microsoft login returns `AuthError::MicrosoftUnavailable` and only offline accounts work. |
| `HERMES_MSA_SCOPE` | Optional OAuth scope override (default `XboxLive.signin offline_access`). |
| `HERMES_CURSEFORGE_API_KEY` | CurseForge API key of this application. Without it, CurseForge is disabled and Modrinth keeps working. |

**Never reuse client IDs or API keys issued to other launchers**: it breaks their terms of use and can get both applications blocked.

---

## 9. Observability, errors, tests, CI, packaging and updates

### 9.1 Logging and telemetry

- `tracing` + `tracing-subscriber` with: output to a rotated file (`tracing-appender`, daily, keep 7) in `<root>/logs/hermes.log`, and a *layer* that feeds the "Launcher logs" page in the UI.
- Spans per Job (`job_id`, `instance_id`) for correlation. Default level `info`; `RUST_LOG=debug` (also shows missing translations) or an option in the UI.
- Redaction: fields marked as secrets are never recorded; URLs with a sensitive query string have the query removed.
- **No remote telemetry by default.** A crash report (the panic hook writes a local `crash-<ts>.txt` with backtrace and version) is only sent if the user clicks "Send report" and reviews its contents. Any future telemetry: opt-in, documented, anonymous.

### 9.2 Error handling

| Layer | Approach |
|---|---|
| Library crates (`core`, `meta`, `net`, `store`, `auth`, `java`, `platforms`, `instance`, `launch`, `sandbox`) | `thiserror` with specific enums (`NetError`, `MetaError`, `StoreError`, `LaunchError`, `SandboxError`…) carrying structured context (URL, path, expected/actual hash). Technical English `Display` for logs; `is_transient()` classification used by the retry logic. Errors the user sees implement `hermes_core::Localize` → `hermes_core::Message` (§3.7). |
| UI boundary (`hermes-app`) | `anyhow::Error` for composition (only in `hermes-app`); conversion to a user-facing error `{ title, message, actions: [Retry, OpenLogs, OpenFolder...], technical: String }` whose title/message are `Message`s resolved by Fluent in the active locale (en-US or pt-BR). |
| Panics | `panic = "unwind"` in the binary; a panic in a tokio task becomes a Job error and does not bring down the UI. No `unwrap()`/`expect()` in production code except for documented invariants (`#![deny(clippy::unwrap_used)]` in the domain crates, tests excluded). |

### 9.3 Tests

- **Unit:** rule evaluation (`os`, `arch`, version regex, `features`), `inheritsFrom` merge, argument substitution, classpath assembly/separators, schema migrations, incremental log4j XML parser, natives extraction with a malicious zip-slip archive, vault encryption/tampering, Fluent id parity between locales.
- **Integration with fixtures:** real, versioned JSONs (version manifest; versions `rd-132211`, `a1.x`, `b1.7.3`, `1.6.4`, `1.7.10`, `1.12.2`, `1.13`, `1.16.5`, `1.19`, `1.20.1`, `1.21.x`, `26.x`; Fabric/Quilt/Forge/NeoForge profiles; asset indexes `pre-1.6`, `legacy`, modern; `.mrpack` and CurseForge `manifest.json`). A fake HTTP server (local, never the internet) to test resume (Range), ETag/304, 429, hash mismatch and mirrors. Today fixtures live in each crate's `tests/`; a shared `hermes-testkit` is planned. "Golden" tests: for each fixture, the generated `LaunchPlan` is compared as a snapshot (`insta`), with normalized paths.
- **Tests never depend on the internet.** Tests that need it, or that change the machine (e.g. a temporary `subst` drive in `hermes-sandbox`), are `#[ignore]`d.
- **Sandbox tests:** `hermes-sandbox`'s integration tests really spawn confined processes on Windows (results in its README).
- **UI tests:** GPUI offers `#[gpui::test]` with `TestAppContext`/`VisualTestContext` and deterministic executor control (`run_until_parked`, `advance_clock`, verified in `executor.rs`). Use them to test entities (`JobManager`, `InstanceList`) and action flows without a real window. **Pixel snapshots** are not a stable public GPUI tool **[to be confirmed; `gpui_platform` exposes `headless()` and a headless renderer on `main`, a possible future basis]** — for now, snapshot the *state* of the models with `insta`.
- **Optional E2E (nightly):** actually launch selected versions headless with a short timeout, checking that the game reaches "Setting user" / resource loading — requires a GPU/Xvfb; run on a dedicated runner.
- **Fuzzing:** `cargo-fuzz` on `.mrpack`/zip/manifest parsers.
- Commands (local toolchain without `rustdoc`): `cargo test -p <crate> --lib --tests`; `cargo clippy -p <crate> --all-targets -- -D warnings` must pass.

### 9.4 CI (GitHub Actions — proposed)

- Matrix: `windows-latest`, `ubuntu-latest`, `macos-latest` (arm64) + `macos-13`/x86_64 if still available **[to be confirmed: runners]**. Toolchain from `rust-toolchain.toml` (1.100.1).
- Steps: `cargo fmt --check`, `cargo clippy --workspace --all-targets -D warnings`, `cargo nextest run`, `cargo deny check` (licenses, advisories, allowed sources), `cargo machete` (unused deps), dependency boundary test (2.3).
- **Licenses:** the project is Apache-2.0, so `deny.toml` only allows permissive, compatible licenses (MIT, MIT-0, Apache-2.0 (incl. LLVM exception), BSD-2/3-Clause, ISC, Zlib, Unicode, MPL-2.0, CC0-1.0, BSL-1.0, CDLA-Permissive-2.0). **GPL/LGPL/AGPL are forbidden**, and GPL code (e.g. from Prism Launcher/MultiMC) must never be copied.
- Cache with `Swatinem/rust-cache`. Linux system dependencies for GPUI (Vulkan/Wayland/X11/xkbcommon/fontconfig) installed in the job **[to be confirmed: exact list for `gpui-pre 0.3.16`]**.
- Reproducible release builds (`--locked`, `SOURCE_DATE_EPOCH`), SBOM (`cargo-cyclonedx`), artifact signing.

### 9.5 Packaging

| Platform | Format | Notes |
|---|---|---|
| Windows | **MSI** (WiX via `cargo-wix` or `cargo-packager`) and/or **MSIX** | Authenticode signing (EV/OV certificate or Azure Trusted Signing). MSIX has its own FS sandbox/virtualization that may conflict with our sandbox, the virtual drive and the virtualized `%APPDATA%` **[to evaluate]**. Per-user install (no admin) by default. Portable `.zip` (`portable.txt` marks it for the updater; data lives next to the executable in every install kind, §5.1). |
| Linux | **AppImage** and **Flatpak** (+ optional `.deb`/`.rpm`, `tar.gz`) | Flatpak: the app already runs inside Flatpak's bubblewrap; creating a nested sandbox requires `flatpak-spawn --sandbox` or specific permissions — **a serious risk for the security differentiator** (see 10.1). AppImage: depends on FUSE; updates via zsync. |
| macOS | **.dmg** with a universal `.app` (arm64 + x86_64) | Developer ID signing + **notarization**; hardened runtime; minimal entitlements. Downloaded Java must also be able to run (quarantine attribute handled by the launcher). |

Fonts embedded in the binary (Inter, JetBrains Mono) are SIL OFL 1.1 and ship with their license texts; Lucide icons are ISC (with MIT parts). `cargo-packager` (CrabNebula) covers MSI/NSIS/DMG/AppImage/deb and has an updater; evaluate it vs. dedicated tools **[decision 10.2]**.

Implemented for Windows: NSIS per-user installer + portable zip, see `docs/06-release.md` (MSI/MSIX not pursued for now).

### 9.6 Signed auto-update

Implemented in `hermes-update` as described below (GitHub Releases hosts `latest.json` + `latest.json.minisig`; channels `stable`/`prerelease`); details and key management in `docs/06-release.md`.


- Channels: `stable`/`beta`. The app checks a **release manifest** (`https://<domain>/releases/<channel>/latest.json` **[domain to be defined]**) with version, notes and, per platform: URL, size, SHA-256.
- The manifest is **signed with Ed25519** (minisign/`ed25519-dalek`); the public key is embedded in the binary. Verification: manifest signature → package hash → (Windows/macOS) OS code signature.
- Anti-rollback: refuse a version lower than the installed one; the manifest has `expires`.
- Applying: Windows — download the MSI and run `msiexec` after closing the app (or App Installer for MSIX); macOS — atomically replace the `.app` after checking `codesign`; AppImage — replace the file; Flatpak/distros — **no auto-update** (delegated to the package manager).
- An update is never applied while an instance is running; restarting is always opt-in.

---

## 10. Risks and open decisions

### 10.1 Risks

| # | Risk | Impact | Mitigation |
|---|---|---|---|
| R1 | **GPUI API instability** (no stable semver; `main` changes bootstrap and signatures — e.g. `Application::new` → `gpui_platform::application()`) | High | Pinned through GPUI Kit (`gpui-kit =0.13.0` → `gpui-pre =0.3.16`); thin adaptation layer in `hermes-app`; GPUI-free domain; GPUI upgrades as planned tasks. |
| R2 | **Microsoft/Mojang app registration**: new Azure client IDs must be approved by Mojang to use `api.minecraftservices.com` **[to be confirmed: current process]** | High (no MSA login) | Start the request early; offline mode works without it; the client ID is configured through `.env` (§8.5). |
| R3 | **Sandbox vs. packaging** (Flatpak, MSIX, macOS notarization) | High | Sandbox proof of concept in each format before choosing; possibly no Flatpak distribution initially. |
| R4 | **Modern Forge/NeoForge requires running the installer processors** (third-party Java code) | Medium/High | Run them in the sandbox without network and with a restricted FS; or consume preprocessed meta. |
| R5 | **ARM64** (Apple Silicon, Linux aarch64, Windows on ARM) without official natives for old versions | Medium | LWJGL override table; tests on real hardware. |
| R6 | **CurseForge**: the API requires a key (`x-api-key`) and terms; some mods have third-party distribution disabled (manual download) | Medium | "Assisted manual download" flow; the project's own API key, configured through `.env` **[to be confirmed: terms]**. |
| R7 | **Technic and FTB legacy**: poorly documented/legacy APIs | Medium | Treat as best effort, covered by fixtures. |
| R8 | **Keyring size limit on Windows** | Medium | Mitigated: encrypted vault with only the key in the keyring (8.4). |
| R9 | **Mojang changes** (year-based versioning, removal of obfuscation/`client_mappings`, Java 25+, new natives layout) | Medium | Never infer from the id; drive everything from the JSON fields; fixtures refreshed by a scheduled job. |
| R10 | **Hardlinks and mods that write to their own jars** | Low/Medium | Reflink preferred; `mods/` read-only in the sandbox; copy option. |
| R11 | **UI memory/CPU usage with huge lists** (mod search, console) | Low | Virtualized lists, event throttling, API pagination. |
| R12 | **`toRealPath()`/JDK 24+ inside the AppContainer** | High | Virtual drive + Hermes-managed runtimes (§5.1.1, `02-sandbox.md` §2.8); costs a visible drive letter during sessions. |
| R13 | **Toolchain pinned to a recent Rust** (1.100.1, required by `gpui-pre-macros`) | Low | Pinned in `rust-toolchain.toml`; `rustup` installs it automatically. |

### 10.2 Decisions

Resolved:

- **GPUI pin:** GPUI Kit (`gpui-kit =0.13.0`, gpui-component 0.13, `gpui-pre =0.3.16`) — not a Zed git revision nor crates.io `gpui` 0.2.x (§3.1).
- **tokio bridge:** own implementation (`hermes_app::rt`), not `gpui_tokio` via git (§4.2).
- **Theme format and API:** our own TOML token format (`hermes-theme`, no GPUI types) mapped to gpui-component's theme in `hermes-app` (§3.6).
- **Windows data directory:** heavy data in `%LOCALAPPDATA%`, configuration in `%APPDATA%` (§5.1).
- **Secret storage on Windows (and elsewhere):** encrypted vault with the key in the keyring (§8.4).
- **Internationalization:** Project Fluent; `en-US` (default/fallback) and `pt-BR`; per-crate `.ftl` files (§3.7).
- **Sandbox on Windows and `toRealPath()`:** virtual drive during sessions + Hermes-managed Java runtimes by default (§5.1.1, `02-sandbox.md` §2.8).
- **Licensing:** Apache-2.0, permissive dependencies only (§9.4).

Still open:

1. **Loader metadata source:** upstream APIs (Fabric/Quilt/Forge/NeoForge + running the installers; current implementation) vs. Prism's meta (`meta.prismlauncher.org`, normalized, includes LWJGL/ARM and log4j fixes; would require authorization and terms review) vs. maintaining our own meta (infrastructure + licensing).
2. **Local indexes:** SQLite vs. JSON files for the search cache, verified hashes and mod metadata.
3. **Content dedupe:** reflink/hardlink/copy — default and whether the user can choose; automatic or manual GC.
4. **log4j patch:** only flags + Mojang's config vs. also replacing the log4j jars with a fixed version.
5. **Groups vs. tags:** keep one group per instance (Prism) or allow multiple tags.
6. **Packaging (Linux/macOS):** appimagetool, flatpak-builder, create-dmg or `cargo-packager`; Flatpak yes/no in the initial release. (Windows resolved: NSIS + portable zip, `docs/06-release.md`.)
7. ~~Auto-update mechanism~~ — resolved: our own minisign-signed manifest (`hermes-update`, `docs/06-release.md`).
8. **Support for "playable" pre-1.6 versions** (fixes for legacy skins/sounds/online): scope and tooling.
9. **Third-party mirrors and proxies** (e.g. BMCLAPI): enabled by default or only by configuration.
10. **Single instance + deep links** (`hermes://`, `modrinth://`/`curseforge://` links): IPC mechanism per OS.
11. **Log upload service** (mclo.gs or another) and the associated privacy policy.
12. **Long classpath strategy for Java 8 on Windows** (argfile not supported).

---

## 11. References

Verified while writing (2026-12):

- GPUI — source code: `zed-industries/zed/crates/gpui/src/executor.rs` (`BackgroundExecutor::spawn`, `timer`, `scoped`; `ForegroundExecutor::spawn`, `block_on`; `TaskExt::detach_and_log_err`), `src/app/context.rs` (`Context::spawn` with `AsyncFnOnce(WeakEntity<T>, &mut AsyncApp)`, `spawn_in`, `notify`, `emit`, `observe`, `subscribe`, `listener`; `background_spawn` via `AppContext`), `src/app.rs` (`Application::run`, `App::open_window`, `set_global`, `global`, `observe_global`), `src/global.rs` (`Global`, `ReadGlobal`, `UpdateGlobal`), `src/app/entity_map.rs` (`Entity::update/read`, `WeakEntity::update -> Result`).
- `zed-industries/zed/crates/gpui_tokio` (`init`, `init_from_handle`, `Tokio::spawn`, `Tokio::spawn_result`, `Tokio::handle`).
- `zed-industries/zed/crates/gpui_platform` (`application()`, `headless()`).
- crates.io: `gpui` 0.2.x; `gpui-kit` and `gpui-component` 0.13.0 (`github.com/longbridge/gpui-kit`); `gpui-pre` 0.3.16. In this repository: `crates/hermes-app/README.md`.
- Mojang: `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` and the version JSONs of `26.3`, `1.20.1`, `1.12.2`, `1.7.10`, `1.6.4`, `b1.7.3`; asset indexes `pre-1.6` (`map_to_resources`), `legacy` (`virtual`); `https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json`.
- Fabric Meta `https://meta.fabricmc.net/v2/`; Quilt Meta `https://meta.quiltmc.org/v3/`; Forge `files.minecraftforge.net/.../maven-metadata.json` and `promotions_slim.json`; NeoForge `maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge`; Prism meta `https://meta.prismlauncher.org/v1/`; Modrinth `https://api.modrinth.com/v2/`.
- CVE-2021-44228 (Log4Shell) and Mojang's announcement about the mitigation in Minecraft: Java Edition.
- Windows sandbox measurements (AppContainer, `toRealPath()`, JDK 24+, `subst` drive): `crates/hermes-sandbox/README.md`.
