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
`LoaderInstaller`/`LoaderInstallRequest`, `FLUENT_EN_US`/`FLUENT_PT_BR`,
`shim::{SHIM_JAR, SHIM_SHA256, SHIM_PROVIDER_CLASS, SHIM_DRIVES_PROPERTY, shim_jar_path, ensure_shim_jar,
shim_jvm_args}`, `plan::map_embedded_paths`, `BuiltPlan::map_embedded_paths`,
`LaunchOptions::writability_shim` (default `true`).

`prepare` and `launch` return `Send` futures (checked at compile time by a unit test that
`tokio::spawn`s them): the UI spawns them as ordinary tokio tasks. Dependency futures whose
`Send` the compiler cannot prove once nested (rust-lang/rust#110338: "`Send`/`FnOnce` is not
general enough") are boxed with `crate::send_boxed`, cancellation checks are plain functions
instead of closures borrowing the token, and the per-file download streams in `hermes-net`
(`Downloader::download_all`) and `hermes-java` (`RuntimeInstaller`) iterate indices instead of
`&spec` closures.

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
   creates and checks itself, and `natives/runtime`: the folder for natives that libraries
   unpack themselves at run time. 1.19–1.21 set `jna.tmpdir`,
   `org.lwjgl.system.SharedLibraryExtractPath` and `io.netty.native.workdir` to the read-only
   root; those arguments are dropped and every one of the three that no version argument points
   at a natives subfolder is set to `natives/runtime` (`prepare::redirect_runtime_extraction`).
   Mods that bundle natives (Controlify's SDL3 and hidapi through JNA, sqlite-jdbc, Netty
   transports, LWJGL modules we did not pre-extract) write there; Balanced loads them, Strict
   refuses them by design (`IMAGE_LOAD_NO_LOW_LABEL`, `docs/02-sandbox.md` §2.9), the mods then
   report the library as missing and the game still starts.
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
3. **No host paths** (sandboxed launches): `BuiltPlan::map_embedded_paths` rewrites host paths
   under a drive's folder that are embedded in free-form strings the plan does not map itself
   (instance JVM arguments such as `-javaagent:C:\...\data\...`, instance environment values),
   at path boundaries only; `plan::tests::sandboxed_plan_hands_the_jvm_no_host_path` checks that
   no argument, environment value, classpath `@argfile` line, grant, `java` or `cwd` of a
   Fabric-like plan in the exe-dir layout spells the host data root. Mapping the drive fails
   closed: `VirtualDrive::acquire` errors abort the launch (no silent fallback to host paths).
4. **Writability shim** (sandboxed launches only, `LaunchOptions::writability_shim`): see below;
   `-Xbootclasspath/a:Z:\libraries\hermesclient\hermes-nio-shim\<hash>\hermes-nio-shim.jar
   -Djava.nio.file.spi.DefaultFileSystemProvider=hermesclient.nio.WritableAccessProvider
   -Dhermesclient.nio.drives=Z=<host data root>` are prepended to the JVM arguments after the
   jar's SHA-256 is verified (rewritten if it differs). **Link broker**
   (`LaunchOptions::link_broker`): `-javaagent:<same jar>` follows them (see below).
5. `Sandbox::spawn` with the ACL ledger at `<instance>/.hermes/acl-ledger.json` (host paths)
   and the drive mapping (the sandbox adds "list this folder only" grants on the drive root and
   the folders leading to each grant, so `Path.toRealPath()` works).
6. Supervision task: stdout/stderr → `LogParser` (incremental log4j XML + plain text, access
   token redacted) → `GameEvent::Log` and `<instance>/logs/launch-<time>.log`; sandbox events;
   `PlaytimeTracker` checkpoint every 60 s; on exit: crash detection (non-zero code and a new file
   in `crash-reports/`), play time recorded, then process → virtual drive → instance lock are
   released and `GameEvent::Exited` is sent. Link broker lines on standard error never reach
   the parser: they become `GameEvent::Request` (validated `GameRequest` or a `BrokerRejection`).

## Writability shim (`java-shim/`, `src/shim.rs`)

Inside the AppContainer the JDK's `checkAccess(WRITE)` — `Files.isWritable()` — returns `false`
for folders and files the game can write (its `AccessCheck` ignores the integrity label; Windows
assumes Medium and the Low-IL token fails no-write-up). `jdk.zipfs` then opens new jars
read-only and Fabric/Quilt die with `error remapping game jars ... client-intermediary.jar.tmp
can't be written`. `java-shim/` is our own (Apache-2.0) default `FileSystemProvider`:

- `hermesclient.nio.WritableAccessProvider` delegates every operation to the platform provider;
  only when the platform **denies `WRITE`** does it test the real thing — open an existing file
  for writing (no truncation, nothing written) or create + delete
  `.hermes-write-probe-*.tmp` in a directory. READ/EXECUTE keep the platform's answer.
  Java 8u51 cannot even evaluate the check on the virtual drive (`FileSystemException: The
  directory is not a subdirectory of the root directory`); then READ and WRITE are answered by
  real opens and EXECUTE stays denied. `-Dhermesclient.nio.debug=true` logs each probe.
- The JDK requires the default provider to own its `FileSystem` and `Path` objects, so
  `ShimFileSystem`/`ShimPath`/`ShimDirectoryStream`/`ShimWatchService` are thin wrappers
  (paths compare equal, `toFile()` works, watch keys report the registered path).
- Installation: `-Djava.nio.file.spi.DefaultFileSystemProvider=<class>` is read by
  `java.nio.file.FileSystems` since **Java 7** (not 9), so Java 8 needs nothing special; the jar
  goes on `-Xbootclasspath/a` (the class is loaded through the system class loader, which
  delegates to the boot loader), which keeps it off the game's class path (Knot, ModLauncher and
  LaunchWrapper never see it). Verified on Java 8u51 (Mojang `jre-legacy`), 17, 21, 25 (Mojang)
  and Temurin 25.
- `getFileStore`: the platform resolves the file's final path (`GetFinalPathNameByHandle`), which
  the container is denied on the virtual drive (`AccessDeniedException`; Java 8u51: "not a
  subdirectory of the root directory"), so Minecraft's system report logged `Failed retrieving
  storage space for jna.tmpdir/java.io.tmpdir/...` and mods checking free space failed. On such a
  `FileSystemException` for an existing path the shim returns a `DriveFileStore` whose space
  figures come from `java.io.File.getTotalSpace()`/`getUsableSpace()`/`getFreeSpace()` on the
  folder (`GetDiskFreeSpaceExW`, which works there); type `unknown`.
- `toRealPath` stays on the virtual drive (`DriveMap`, `-Dhermesclient.nio.drives=Z=<host
  folder>|...`, set by `shim_jvm_args` from the drive guards). The JDK's `toRealPath` returns the
  *final* path as soon as a component is a reparse point (a junction, a OneDrive/Dropbox
  placeholder): `GetFinalPathNameByHandle` (denied to the container on the drive on our test
  machine, `AccessDeniedException`) or, when that answers, the **host** path. The application
  class loader resolves every class path entry this way at startup, so Fabric's own code source
  could be `C:\Users\<user>\Desktop\Hermes\data\libraries\...\fabric-loader.jar`, and
  `LibClassifier` → `LoaderUtil.normalizeExistingPath` → `toRealPath` on it needs list rights on
  `C:\Users\<user>` → `UncheckedIOException: AccessDeniedException` (user report, Fabric 0.20.1).
  `ShimPath.toRealPath` now (1) resolves a host path inside a drive's folder through the drive,
  (2) translates a host result back to the drive, and (3) when following links fails on the
  drive, resolves without following them (still the real case, no `.`/`..`). Measured by
  `tests/nio_shim.rs` on Java 8u51/17/21/25: a file behind a junction failed with
  `AccessDeniedException` before and resolves to `Z:\...` after; a host path resolves to `Z:\...`.
  Not covered: class path entries crossing a reparse point whose final path is denied are dropped
  by the JDK's boot class loader setup itself, before any provider runs (keep `libraries/` and
  `versions/` free of junctions).
- `java.io.File.canWrite()` is not affected (on Windows it only checks the read-only attribute;
  it answers `true` even for read-only grants inside the container).
- Build: `java-shim/build.ps1 -Jdk <JDK 17>` (javac `--release 8`, `-Xlint:all -Werror`, jar
  entries sorted, fixed timestamp, fixed manifest with the agent's `Premain-Class` and
  `Can-Retransform-Classes`) — rebuilding twice gives the same bytes.
  The jar is committed and embedded with `include_bytes!`; `SHIM_SHA256` pins it (unit test) and
  `ensure_shim_jar` checks the embedded bytes and the copy at
  `<data>/libraries/hermesclient/hermes-nio-shim/<hash prefix>/hermes-nio-shim.jar` (read-only for
  the game, like every library) before each launch.

## Link broker (`java-shim/src/hermesclient/broker/`, `src/broker.rs`)

The sandbox blocks child processes, so Minecraft's "open link" (`rundll32
url.dll,FileProtocolHandler <uri>` since 1.13), "open folder" buttons, older `cmd /c start`
commands and `java.awt.Desktop.browse/open` (1.8–1.12 chat links) used to fail silently. The
shim jar is also a Java agent:

- `Agent.premain` (`-javaagent`, the jar is on the boot class path too) makes `java.base` and
  `java.desktop` read the boot loader's unnamed module (Java 9+), then retransforms
  `ProcessBuilder` and `Desktop`, one class at a time. LWJGL 2's `org.lwjgl.Sys` is patched when
  it loads. If anything fails, the class keeps its original code and a `[hermes-broker]` line
  explains why.
- `Patcher` adds a 12-byte prologue (`Hook.x(arg)`; when it handles the call, return its result)
  without a bytecode library. The length keeps `tableswitch` padding, exception ranges shift, and
  one `same_locals_1_stack_item` frame goes first in the StackMapTable. Debug tables of the
  patched method are dropped. On Java 8 the JVM hands CDS classes over without their
  StackMapTable. Boot classes are not verified by default, so this works, but
  `-XX:+BytecodeVerificationLocal` makes the retransformation fail (safely).
- `Hook` recognizes only commands that open a single target. For those it writes
  `##hermes-broker/1 open <ASCII URI>` to the real standard error (`FileDescriptor.err`;
  Minecraft and Forge replace `System.err`) and returns a process that already exited with 0.
  Every other command runs the JDK code and meets the sandbox.
- `broker::BrokerContext::resolve` treats the line as hostile. It accepts `http`/`https` without
  credentials (≤ 2 KiB, host in punycode) as `GameRequest::OpenUrl`. It accepts `file:` URIs
  mapped back through the virtual drive and canonicalized inside the instance folder as
  `GameRequest::ShowPath`. Anything else becomes a `BrokerRejection`.
- The app asks before opening a link and rate-limits requests (`hermes-app`
  `services/game_links.rs`).
- On Java 8 the agent jar is appended to `java.class.path` (not on 9+). It has no mod metadata, so
  LaunchWrapper and FML ignore it.

## Tests

- `tests/link_broker.rs` (gated like `nio_shim.rs`): a probe in the AppContainer opens a link the
  1.13+ way, a folder, and a `Desktop.browse` link, and runs another command. On Java 8, 17, 21
  and 25 the three requests reach the launcher, validated, and the other command is still
  blocked.

`cargo test -p hermes-launch --lib --tests`: unit tests (placeholders, argfile escaping, log
parser, natives extraction, asset materialization, pins, Fluent ids, shim jar hash/repair,
`prepare`/`launch` futures spawnable).

`tests/nio_shim.rs` (ignored, `HERMES_E2E=1`, needs a JDK ≥ 9 `javac` — `HERMES_JAVAC` or the
newest `C:\Program Files\Java\jdk-*`): runs `tests/fixtures/ShimProbe.java` in the real
AppContainer through the virtual drive with every managed runtime, without and with the shim.

| Runtime | Without shim | With shim |
|---|---|---|
| Mojang 8u51, 17.0.21, 21.0.13, 25.0.5; Temurin 25.0.1 | `isWritable` dir/file `false/false`, `zipfs` opens read-only → `ReadOnlyFileSystemException` | `isWritable` dir/file `true/true`, read-only grant `false`; `isReadable` `true`; new jar via `zipfs` written; `toRealPath` on dir, file and a jar in `libraries/` OK; `createTempFile`, `walkFileTree`, `WatchService` (key/path identity) OK; no probe files left |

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
| Fabric 1.21.1 (loader 0.20.1 + Fabric API 0.116.19, 54 mods) | Mojang 21 | **OK** with the writability shim — "Fabric is preparing JARs on first launch" (remap) then the first-run accessibility screen. Without the shim: `error remapping game jars` / `client-intermediary.jar.tmp can't be written` | ~28 s first launch (remap), ~15 s | `design/impl/launch-fabric-1.21.1.png` |
| Quilt 1.21.1 (loader 0.30.2 + Fabric API) | Mojang 21 | **OK** with the shim (54 mods) | ~46 s first launch | `design/impl/launch-quilt-1.21.1.png` |
| Fabric 26.3 (loader 0.20.1 + Fabric API 0.169.0) | Temurin 25 (imported) | **OK** (50 mods; unobfuscated, no remap) | ~30 s | `design/impl/launch-fabric-latest-release.png` |
| Fabric 1.16.5 (loader 0.20.1 + Fabric API 0.42.0, 49 mods) | Mojang 8u51 | **OK** with the shim (remap on Java 8; title screen "Minecraft 1.16.5/Fabric (Modded)") | ~14 s | `design/impl/launch-fabric-1.16.5.png` |

The rows above were re-run with the shim installed (every sandboxed launch now gets it):
vanilla 1.21.1 (~8 s), 26.3 (~12 s), 1.12.2 (~3 s; one run of three crashed natively in LWJGL 2's
`OpenAL64.dll` while opening the audio device, unrelated to the shim, the other two passed) and
Forge 1.20.1 (~14 s) still reach the menu.

System Java (same machine and day, latest release 26.3, Balanced, data root `%TEMP%\hermes-e2e`):

| Case | Java | Result | Time to menu | Screenshot |
|---|---|---|---|---|
| `e2e_system_jdk_latest_release` | Temurin 25.0.1 from `C:\Program Files\Java\jdk-25` (`JavaMode::Path`) | **OK** — data root on `Y:`, JDK home on `X:` (`X:\bin\javaw.exe`), preflight passed, `OpenAL initialized`, both drives removed after `kill()`; no ACL written under `Program Files` | ~12 s | `design/impl/launch-system-jdk-latest-release.png` |
| `e2e_imported_jdk_latest_release` | same JDK copied by `import_system_java` (431 files, 289 MB, 1.5 s) | **OK** — runs from `Y:\java\imported-eclipse-adoptium-25-x64\bin\javaw.exe`, no extra drive | ~12 s | `design/impl/launch-imported-jdk-latest-release.png` |

No JDK needed the import fallback on this machine; it is the only JDK ≥ 24 installed
(JDK 24 and other vendors were not available to test). Forge/NeoForge installer processors
still receive the Java's host path (`forge/processors.rs` maps only the data root): a system
JDK ≥ 24 chosen for a Forge install would fail there; import it or use a managed runtime.

Fabric root cause (reproduced in `hermes-sandbox/tests/virtual_drive.rs` and
`tests/nio_shim.rs`): inside any AppContainer `Files.isWritable()` returns `false` for writable
paths, so `jdk.zipfs` opens the remapper's output jar read-only. Fixed by the writability shim
(above). E2e caveat: several agents shared `%TEMP%\hermes-e2e` during these runs; a concurrent
harness calling `VirtualDrive::cleanup_stale` on the same root removed the live `Z:` mapping
twice (`FileNotFoundException: Z:\libraries\...` mid-game, and an `AccessDeniedException` in
Knot's `toRealPath` once); on a quiet machine every case above passed. One launcher process per
data root is assumed.

Problems found and fixed during the runs:
1. `UnsatisfiedLinkError: ...\tmp\lwjgl_<user>\3.3.3+5\x64\lwjgl.dll: Access is denied` — LWJGL
   extracted its own DLLs (Low label) → natives off the classpath + `org.lwjgl.librarypath`.
2. 26.3 `AccessDeniedException: ...\natives\lwjgl\3.4.3+4` from `NativeLibrariesBootstrap` →
   per-kind natives subfolders writable.
3. Forge `ResolutionException: Module minecraft contains package net.minecraft.server, module
   _1._20._1 exports...` → no vanilla jar on the classpath for modern Forge/NeoForge.
4. Controlify (Fabric 1.21.1): `UnsatisfiedLinkError: ... Failed to create temporary file for SDL3
   library: The directory is not a subdirectory of the root directory` (same for `hidapi`). Two
   causes: (a) since JDK 21.0.2, `java.io.File.createTempFile` calls
   `GetVolumeInformationW("Z:\")` (`WinNTFileSystem.getNameMax`), which fails inside the
   AppContainer with `ERROR_DIR_NOT_ROOT` unless the container may query the DOS device link →
   `hermes-sandbox` grants the container SID `SYMBOLIC_LINK_QUERY` on the drive's link at spawn;
   (b) `jna.tmpdir` pointed at the read-only `natives/` root → `natives/runtime` (step 5).
   Measured with a probe mod: `File.createTempFile` failed on every drive folder (also the
   writable `tmp/`), `Files.createTempFile` worked; with the grant `GetVolumeInformationW`
   succeeds and Controlify logs `Successfully loaded SDL3 natives`.

Harmless warnings seen in every sandboxed run: oshi WMI/PDH queries denied
(`COM exception querying Win32_Processor ... Access is denied`), `Could not authorize you against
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
  the user adds it (below); a ModLoader zip listed after the loader is moved in front of it, and
  without one the launch fails with `launch-legacy-modloader-required`.
- **ModLoader / ModLoaderMP** (`legacy::modloader`): ModLoader has no official or redistributable
  source, so Hermes never downloads it. `inspect_jar_mod` + `add_jar_mod` are the "Add ModLoader
  jar" flow: zip validated, `ModLoader.class` found (also inside one top folder, flattened),
  version read from the class (`b1.7.3`, `1.2.5`), SHA-256 compared with the archived official
  releases (`KNOWN_MODLOADER`, digests from MCArchive), copied to `<instance>/jarmods/` and
  ordered ModLoader → ModLoaderMP → loader → other jar mods; notices (`JarModNotice`) are
  localized. `install_modloader_mp` downloads ModLoaderMP from Modrinth (archived there with the
  author's permission; SHA-1 and size verified).
- **Applet-style launch** (`legacy::fixes::needs_applet_launch`): ModLoader cannot run under
  LaunchWrapper (its `jar:` code sources make ModLoader fail with "URI is not hierarchical"), so
  when the patched jar contains ModLoader and no FML relauncher the main class becomes
  `dev.hermesclient.legacyfix.LegacyLaunch` (our own `MinecraftApplet` host in the legacy jar).
- **Legacy fixes** (`legacy::fixes`, `java/legacyfix/`, see `docs/legacy-research.md`): our own
  Java agent (Java 7 bytecode, built by `java/legacyfix/build.ps1`, embedded; a unit test checks
  the jar matches the sources) added with `-javaagent` for `pre-1.6`/`legacy` asset layouts
  unless `launch.disable_legacy_fixes`. It rewrites the retired skin/cape/resource/session/
  telemetry URLs in the game's constant pools to an in-process `hermeslegacy:` handler: skins
  and capes from the current profile/texture APIs (64×32), the dead resource index fails fast so
  the game installs the sounds placed in `resources/`, and `joinserver.jsp` uses the session
  server. No proxy, no socket. When the sandbox gives the game no internet access (any network
  policy but "Allow all", e.g. Strict), the launcher fetches the player's own skin/cape before
  the launch (`legacy::textures`) into `<instance>/launch/legacy-textures/` (read-only for the
  game) and the agent serves them from disk (`textures=` option); see `docs/02-sandbox.md` §5.3.1.
- **FML 1.3–1.5 runtime files** (`legacy::fml`): the names/SHA-1s are read from
  `CoreFMLLibraries.class` and `fmlversion.properties` of the patched jar and the files are
  pre-placed in `<gameDir>/lib/` from `hermes_meta::library_corrections().fml_library`
  (cache `<data>/meta/fmllibs/`). Only bytes whose SHA-1 is embedded in that FML build are used.
- **Library corrections** (`hermes-meta`, `data/library-corrections.json`): verified plain-jar
  replacements (URL, SHA-1, size, documented source) for libraries of old Forge/Technic
  metadata; applied by `hermes_meta::library::resolve_library` and the legacy Forge installer.
- **Technic** (`legacy::technic`): `detect_technic_pack(game_dir, api_minecraft)` +
  `apply_to_config` (`bin/modpack.jar` with `version.json` → loader from it; without →
  jar mod, version from `fmlversion.properties`; `bin/version.json`; else vanilla).
  `finalize_technic_import(repo, id, solder_minecraft)` is the import hook to call once the pack
  files are extracted into the instance.
- **MultiMC / Prism exports** (`legacy::mmc`): `inspect_mmc_zip` / `import_mmc_zip` read
  `instance.cfg` + `mmc-pack.json` + `patches/` (jar mod components, `customjar`, loaders) or old
  `instMods/` instances and create the instance (used by the app's "Import file").
- Very old versions: `map_to_resources`/`virtual` assets are materialized by `prepare`;
  Mojang's ≤ 1.5.2 JSONs start through LaunchWrapper; Java 8 is required up to 1.12.2 Forge.
  Skins/capes/sounds of ≤ 1.5.2 are handled by the legacy fixes above.
- Applet-era versions on Windows: `APPDATA` points at the instance folder so the game's and
  FML's `%APPDATA%\.minecraft` is the instance game directory (`legacy::appdata_override`).
- Forge processors with a system JDK 24+ outside the data root map that Java home to an extra
  virtual drive (`forge::java_home_needing_drive`), like the game launch.

Real legacy launches (`tests/legacy_e2e.rs`, Balanced sandbox, virtual drive, offline account,
2026-12-07): vanilla 1.2.5 and 1.5.2, Forge 1.2.5 (3.4.9.171), 1.4.7 (6.6.2.534),
1.5.2 (7.8.1.738), 1.6.4 (9.11.1.1345), 1.7.10 (10.13.4.1614), 1.12.2 (14.23.5.2859) all reach
the main menu (screenshots `design/impl/legacy-*.png`).

Added 2026-12-07 (`HERMES_E2E_ROOT` = a separate temporary root): ModLoader 1.2.5 alone,
ModLoader b1.7.3, Forge 1.2.5 3.2.3.108 + ModLoader + ModLoaderMP, Tekkit Classic 3.1.2 from
the Technic Solder API (42 mods), a MultiMC-format export imported and launched, and skins/capes
in-world on 1.2.5 and 1.5.2 (`design/impl/legacy-fixes-skins-*.png`).

```text
$env:HERMES_E2E="1"; cargo test -p hermes-launch --test legacy_e2e -- --ignored --test-threads=1 --nocapture
```
