# hermes-launch

Launch pipeline (`docs/01-architecture.md` §6): resolves the version, downloads and verifies
every file, picks Java, builds the immutable `hermes_core::LaunchPlan`, runs it through
`hermes-sandbox` and supervises the game session. Forge/NeoForge installation lives in
`src/forge/` (separate module, see its docs) and plugs in through the `LoaderInstaller` hook.

## Public API

```rust
let ctx = LaunchContext::new(dirs, http)          // DataDirs + hermes_net::HttpClient
    .with_global_config(&global)                  // Java defaults, download limits (optional)
    .with_forge_installer();                      // Forge/NeoForge (optional; else UnsupportedLoader)

let creds = Credentials::for_account(&accounts, &id).await?;   // ensure_fresh for Microsoft
// or Credentials::offline("Steve")                             // offline UUID + dummy token

let prepared: PreparedLaunch = prepare(&ctx, LaunchRequest::new(instance_id, creds), progress, &cancel).await?;
prepared.warnings;          // Vec<LaunchWarning> (Localize): Java outside data root, TOFU pins, removed JVM args...
prepared.java;              // SelectedJava { path, home, major, vm, managed }
prepared.preview_plan()?;   // BuiltPlan with host paths ("Export launch command", secrets masked by display_command)

let mut session: GameSession = launch(prepared, LaunchOptions::default()).await?;
session.pid(); session.report();             // hermes_sandbox::SpawnReport (isolation, ACLs, virtual drive)
session.display_command();                   // secrets masked
let mut events = session.take_events().unwrap();   // mpsc::UnboundedReceiver<GameEvent>
//   GameEvent::Log(LogLine { time, level, thread, logger, message, stream })   (redacted)
//   GameEvent::Sandbox(SandboxEvent)
//   GameEvent::Exited(ExitInfo { code, killed, crashed, crash_report, early_exit, ntstatus_hint, duration_secs, log_file })
let control = session.control();             // clonable SessionControl::kill()
session.kill()?; let info = session.wait().await;
```

Other public items: `LaunchError`/`LaunchWarning`/`ExitInfo` (`Localize`, ids `launch-*`),
`QuickPlay` (`Singleplayer`/`Multiplayer`/`Realms`; defaults to the instance's
`auto_join_server`), `InstanceLayout`, `LogParser`/`Redactor`, `args::Substitutions`,
`natives::extract_natives`, `files::LibraryPins`, `java::find_managed`,
`LoaderInstaller`/`LoaderInstallRequest`, `FLUENT_EN_US`/`FLUENT_PT_BR`.

System Java in the sandbox: `SelectedJava::needs_home_drive(root)`, `JAVA_HOME_DRIVE_MIN_MAJOR`
(24), `LaunchError::SystemJavaSandbox { path, major, stage: SystemJavaStage::{Drive, Spawn,
Startup}, detail }`, `LaunchError::suggested_action() -> Option<LaunchAction>`
(`LaunchAction::ImportJava { home, major }`, `Localize`: `launch-action-import-java`) and
`import_system_java(&ctx, home, &progress, &cancel) -> SelectedJava` (copies the Java into
`<data>/java/imported-<vendor>-<major>-<arch>/` through `hermes_java::import_runtime`, progress
as `Stage::InstallingJava` + items/bytes; `Auto` instances then pick it automatically, `Path`
instances should store the returned `path`).

## What `prepare` does

1. Loads the instance (`hermes-instance`) and **acquires its `InstanceLock`**, held by the
   `PreparedLaunch` and then by the session until the game exits.
2. Version JSON from the Mojang manifest (`hermes-meta`); Fabric/Quilt profile through
   `MetaClient::loader_profile` + `resolve` (inheritsFrom merge); Forge/NeoForge through the
   configured `LoaderInstaller` (Java for the processors is selected first).
3. Java: `required_java_major` (or the instance override; Forge ≤ 1.12 → exactly 8).
   `JavaMode::Managed` (default): Hermes runtime under `<data>/java`, installed on demand
   (Mojang runtime manifest, Adoptium fallback). `Auto`/`Path`: system Java, flagged with
   `LaunchWarning::JavaOutsideDataRoot`. A system JDK ≥ 24 is no longer refused: `launch` runs it
   from its own virtual drive (below).
4. Libraries for the current OS (`resolve_libraries`), client jar
   (`versions/<game>/<game>.jar`), log4j config (`assets/log_configs/`), asset index and objects,
   all through `Downloader::download_all` with SHA-1 verification and progress. Libraries without
   a published SHA-1 are pinned on first download in `<data>/meta/library-pins.json` (TOFU).
   Asset objects already present with the right size are trusted (the name is the hash).
   `virtual` indexes are materialized in `assets/virtual/<id>/`, `map_to_resources` in
   `<gameDir>/resources/`.
5. Natives: `<instance>/natives` is recreated; native files (`.dll/.so/.dylib/.jnilib`) of both
   classic (LWJGL 2, `extract.exclude` honoured) and new-format `natives-*` jars are extracted
   **flattened** (no zip-slip possible) into the root and into every folder the JVM arguments
   point LWJGL/`java.library.path` to (26.x uses `natives/java`, `natives/lwjgl`; `jna`/`netty`
   are created). JNA's `jnidispatch` is pre-extracted and exposed with `-Djna.boot.library.path`,
   LWJGL gets `-Dorg.lwjgl.librarypath=<natives>` and the native-only `natives-*` jars are kept
   **off the classpath**. Why (measured): files written by the sandboxed game get the Low
   integrity label and the `IMAGE_LOAD_NO_LOW_LABEL` mitigation refuses to load them
   (`UnsatisfiedLinkError: ...\tmp\lwjgl_<user>\...\lwjgl.dll: Access is denied`); with the
   jars on the classpath LWJGL 3 insists on extracting (and test-loading) its own copies.
   `natives/` is read-only for the game except the 26.x per-kind subfolders
   (`natives/lwjgl`, `/jna`, `/netty`, `/java`), which Mojang's `NativeLibrariesBootstrap`
   creates and checks itself.
6. Classpath: libraries in order, then the client jar — except for modern Forge/NeoForge
   (BootstrapLauncher/ModLauncher), where the vanilla jar would become a second module exporting
   the same packages (`ResolutionException: Module minecraft contains package net.minecraft.server`).
7. Arguments: rules evaluated with features (`has_custom_resolution`, Quick Play when
   supported), legacy `minecraftArguments` versions get `-Djava.library.path`, `-cp` and
   `--width/--height`. JVM flags: memory + GC preset (`hermes-java`), `-Djava.io.tmpdir` and
   `-Duser.home` inside the instance, `-Dlog4j2.formatMsgNoLookups=true` + the Mojang log4j
   config, sanitized instance/global extra args (`sanitize_jvm_args`).

## What `launch` does

1. Sandboxed (Balanced/Strict) on Windows: `VirtualDrive::acquire(<data root>)` maps the data
   root to a free drive letter (Z: downwards), reference counted across concurrent sessions and
   removed when the last game exits. A **system JDK ≥ 24 outside the data root** gets a second,
   independent drive whose root is its home (`X:\bin\javaw.exe`; JDK 24+ loads
   `java.security` through `toRealPath()`, which the AppContainer cannot do on
   `C:\Program Files\...`). Paths are translated with `hermes_sandbox::map_any` over both
   mappings (the Java one as the plan spells the home, so junction/symlink homes still map).
   Before the game, a **preflight** runs `java -XshowSettings:security:properties -version` in
   the same sandbox (same drives, env, grants; ~0.1 s), which loads `java.security`. If the
   letter cannot be mapped, the preflight cannot be spawned or it exits non-zero, `launch`
   returns `LaunchError::SystemJavaSandbox` (Fluent `launch-error-system-java-sandbox`) whose
   `suggested_action()` is `LaunchAction::ImportJava`. With `LaunchOptions::virtual_drive =
   false` such a Java is refused with `JavaOutsideDataRoot` (same action). JDK ≤ 23 outside the
   root keeps its host path (works, as before).
2. Builds the `LaunchPlan` with every path on that drive (`Z:\libraries\...`): classpath in an
   `@argfile` (`<instance>/launch/classpath.args`) for Java 9+; Java 8 keeps `-cp` (short thanks
   to the drive) and falls back to the `CLASSPATH` variable if the command line would exceed the
   Windows limit. Minimal environment (`SystemRoot`, `PATH` = System32, `TEMP`/`TMP` → instance
   `tmp`, `USERPROFILE`/`APPDATA`/`LOCALAPPDATA` → instance `home`, CPU variables) plus the
   instance `launch.env`. Grants: read-only `libraries/`, `assets/`, `versions/<game>/`,
   `natives/`, `launch/` (+ Java home, by the sandbox); read-write `.minecraft/`, `home/`, `tmp/`.
3. `Sandbox::spawn` with the ACL ledger at `<instance>/.hermes/acl-ledger.json` (host paths)
   and the drive mapping (the sandbox adds "list this folder only" grants on the drive root and
   the folders leading to each grant, so `Path.toRealPath()` works).
4. Supervision task: stdout/stderr → `LogParser` (incremental log4j XML + plain text, access
   token redacted) → `GameEvent::Log` and `<instance>/logs/launch-<time>.log`; sandbox events;
   `PlaytimeTracker` checkpoint every 60 s; on exit: crash detection (non-zero code and a new file
   in `crash-reports/`), play time recorded, then process → virtual drive → instance lock are
   released and `GameEvent::Exited` is sent.

## Tests

`cargo test -p hermes-launch --lib --tests`: unit tests (placeholders, argfile escaping, log
parser, natives extraction, asset materialization, pins, Fluent ids).

`tests/e2e.rs` (ignored, `HERMES_E2E=1`): real launches, see results below.

```text
$env:HERMES_E2E="1"; cargo test -p hermes-launch --test e2e -- --ignored --test-threads=1 --nocapture
```

## Real launch results (Windows 11 Pro 10.0.26200, RTX 5070 Ti driver 32.0.16.2101, 2026-12-07)

Offline account, Balanced profile (AppContainer + Job + mitigations, `internetClient`), Hermes-managed
Mojang runtimes, everything through the virtual drive (`Z:`), temporary data root
`%TEMP%\hermes-e2e`. "Ready" = log line `OpenAL initialized` / `Sound engine started` after the
OpenGL context and resource reload; then a screenshot and `kill()`.

| Case | Java | Result | Time to menu | Screenshot |
|---|---|---|---|---|
| Vanilla 1.21.1 | Mojang 21 | **OK** title screen, OpenGL + OpenAL on the headset | ~8 s | `design/impl/launch-vanilla-1.21.1.png` |
| Vanilla 26.3 (latest release) | Mojang 25 | **OK** — `Using graphics backend OpenGL, using drivers: 3.3.0 NVIDIA 621.01`, `Using graphics device: NVIDIA GeForce RTX 5070 Ti`; JDK 25 `java.security`/`toRealPath` fine via `Z:` | ~12 s | `design/impl/launch-latest-release.png` |
| Vanilla 1.12.2 (LWJGL 2, `minecraftArguments`) | Mojang 8 | **OK** (`-cp` on the command line, short thanks to `Z:`) | ~4 s | `design/impl/launch-vanilla-1.12.2.png` |
| Forge 1.20.1 (47.4.28, via `src/forge`) | Mojang 17 | **OK** title screen | ~14 s | `design/impl/launch-forge-1.20.1.png` |
| Fabric 1.21.1 (loader 0.20.1 + Fabric API) | Mojang 21 | **FAILS**: `RuntimeException: error remapping game jars [Z:\versions\1.21.1\1.21.1.jar]` / `IOException: the jar file Z:\instances\...\.minecraft\.fabric\remappedJars\minecraft-1.21.1-0.20.1\client-intermediary.jar.tmp can't be written` | — | — |

System Java (same machine and day, latest release 26.3, Balanced, data root `%TEMP%\hermes-e2e`):

| Case | Java | Result | Time to menu | Screenshot |
|---|---|---|---|---|
| `e2e_system_jdk_latest_release` | Temurin 25.0.1 from `C:\Program Files\Java\jdk-25` (`JavaMode::Path`) | **OK** — data root on `Y:`, JDK home on `X:` (`X:\bin\javaw.exe`), preflight passed, `OpenAL initialized`, both drives removed after `kill()`; no ACL written under `Program Files` | ~12 s | `design/impl/launch-system-jdk-latest-release.png` |
| `e2e_imported_jdk_latest_release` | same JDK copied by `import_system_java` (431 files, 289 MB, 1.5 s) | **OK** — runs from `Y:\java\imported-eclipse-adoptium-25-x64\bin\javaw.exe`, no extra drive | ~12 s | `design/impl/launch-imported-jdk-latest-release.png` |

No JDK needed the import fallback on this machine; it is the only JDK ≥ 24 installed
(JDK 24 and other vendors were not available to test). Forge/NeoForge installer processors
still receive the Java's host path (`forge/processors.rs` maps only the data root): a system
JDK ≥ 24 chosen for a Forge install would fail there; import it or use a managed runtime.

Fabric root cause (reproduced in `hermes-sandbox/tests/virtual_drive.rs`): inside any
AppContainer `Files.isWritable()` returns `false` for writable paths (the JDK's `AccessCheck`
ignores the integrity label and Windows assumes Medium for the Low-IL token), so `jdk.zipfs`
opens the remapper's output jar read-only. Not related to `toRealPath`, which works. Fix options:
hermes-sandbox README, risk 9. Fabric on unobfuscated versions (26.x) does not remap and is
expected to work (not run).

Problems found and fixed during the runs (all in this crate):
1. `UnsatisfiedLinkError: ...\tmp\lwjgl_<user>\3.3.3+5\x64\lwjgl.dll: Access is denied` — LWJGL
   extracted its own DLLs (Low label) → natives off the classpath + `org.lwjgl.librarypath`.
2. 26.3 `AccessDeniedException: ...\natives\lwjgl\3.4.3+4` from `NativeLibrariesBootstrap` →
   per-kind natives subfolders writable.
3. Forge `ResolutionException: Module minecraft contains package net.minecraft.server, module
   _1._20._1 exports...` → no vanilla jar on the classpath for modern Forge/NeoForge.

Harmless warnings seen in every sandboxed run: oshi WMI/PDH queries denied
(`COM exception querying Win32_Processor ... Access is denied`), `Failed retrieving storage space
for jna.tmpdir/...` (free-space query on read-only folders), `Could not authorize you against
Realms server: Failed to parse into SignedJWT: 0` (offline token). First launch of a version
downloads Java + assets (1.21.1: ~63 s; 26.3: ~70 s; Forge install with processors: ~90 s);
later launches prepare in < 1 s.

## Legacy versions (`src/legacy/`)

Original implementation from public formats, the Forge Maven metadata and analysis of the
official Forge artifacts (no code from other launchers).

- **Jar mods** (`legacy::jarmod`, instance `[[jar_mods]]` = `hermes_core::instance::JarMod
  { path, source, sha1, enabled, before_loader }`, paths relative to the instance folder):
  merged over the vanilla client jar in order (later wins), `META-INF` signatures dropped and
  the manifest replaced, entry names normalized and zip-slip/size checked, entries copied raw.
  Output `<instance>/.hermes/jarmod/<sha1 of inputs>.jar`, reused while the inputs are
  unchanged; it replaces the vanilla jar on the classpath (and in the read-only grants).
- **Forge ≤ 1.5.2** (`legacy::forge`): `forge-<mc>-<v>-universal.zip`, else `-client.zip`
  (1.2.x, first 1.3.2 builds) from `maven.minecraftforge.net`, verified with the published
  `.sha1`, applied as a jar mod. Forge 1.2.5 builds before 3.2.4.110 do not bundle ModLoader:
  the user must add ModLoader as a jar mod with `before_loader = true`
  (`launch-legacy-modloader-required`); there is no official/stable ModLoader source.
- **FML 1.3–1.5 runtime files** (`legacy::fml`): the names/SHA-1s are read from
  `CoreFMLLibraries.class` and `fmlversion.properties` of the patched jar and the files are
  pre-placed in `<gameDir>/lib/` from `hermes_meta::library_corrections().fml_library`
  (cache `<data>/meta/fmllibs/`). Only bytes whose SHA-1 is embedded in that FML build are used.
- **Library corrections** (`hermes-meta`, `data/library-corrections.json`): verified plain-jar
  replacements (URL, SHA-1, size, documented source) for libraries of old Forge/Technic
  metadata; applied by `hermes_meta::library::resolve_library` and the legacy Forge installer.
- **Technic** (`legacy::technic`): `detect_technic_pack(game_dir, api_minecraft)` +
  `apply_to_config` (`bin/modpack.jar` with `version.json` → loader from it; without →
  jar mod; `bin/version.json`; else vanilla).
- Very old versions: `map_to_resources`/`virtual` assets are materialized by `prepare`;
  Mojang's ≤ 1.5.2 JSONs start through LaunchWrapper; Java 8 is required up to 1.12.2 Forge.
  **Later "legacy fixes" task**: skins/capes/sounds of ≤ 1.5.2 come from dead servers
  (`s3.amazonaws.com/MinecraftSkins`, `MinecraftResources`) — no proxy is implemented.
- Applet-era versions on Windows: `APPDATA` points at the instance folder so the game's and
  FML's `%APPDATA%\.minecraft` is the instance game directory (`legacy::appdata_override`).
- Forge processors with a system JDK 24+ outside the data root map that Java home to an extra
  virtual drive (`forge::java_home_needing_drive`), like the game launch.

Real legacy launches (`tests/legacy_e2e.rs`, Balanced sandbox, virtual drive, offline account,
2026-12-07): vanilla 1.2.5 and 1.5.2, Forge 1.2.5 (3.4.9.171), 1.4.7 (6.6.2.534),
1.5.2 (7.8.1.738), 1.6.4 (9.11.1.1345), 1.7.10 (10.13.4.1614), 1.12.2 (14.23.5.2859) all reach
the main menu (screenshots `design/impl/legacy-*.png`).

```text
$env:HERMES_E2E="1"; cargo test -p hermes-launch --test legacy_e2e -- --ignored --test-threads=1 --nocapture
```
