# hermes-sandbox

Runs a `hermes_core::LaunchPlan` confined, according to a `hermes_core::SandboxPolicy`.
Design: `docs/02-sandbox.md` (§2 Windows, §5 broker/network, §9 phases). This crate covers
phases **F1** (Job Object + AppContainer, Allow/Block network) on Windows, built directly on the
official `windows` crate (no `rappct`, no code copied from GPL projects; the Chromium sandbox was
only a conceptual reference).

## Public API

```rust
let mut game = Sandbox::spawn(&plan, &policy, &SpawnOptions::default())?; // needs a tokio runtime
game.pid();                       // u32
game.report();                    // &SpawnReport: isolation level, AppContainer name/SID, capabilities,
                                  // Job limits, UI restrictions, mitigations, ACL grants applied
let out = game.take_stdout();     // Option<ProcessOutput>: tokio AsyncRead
let err = game.take_stderr();
let events = game.take_events();  // Option<mpsc::UnboundedReceiver<SandboxEvent>>
game.check_startup(Duration::from_secs(10)).await?; // Err(AppContainerFailed{stage: EarlyExit}) on early death
game.wait().await?;               // ExitStatus { code }
game.kill()?;                     // TerminateJobObject: kills the whole Job
drop(game);                       // closes the only Job handle => KILL_ON_JOB_CLOSE kills the game
```

Other items:

- `SpawnOptions { allow_lan, experimental_lpac, process_mitigations, block_low_label_images, grant_java_home, label_read_write_low, acl_ledger, virtual_drive, extra_drives }`
  (`drives()` lists all of them).
- Virtual drive (decision "option A", see below): `VirtualDrive::acquire(root) -> VirtualDriveGuard`
  (`letter()`, `map(host_path)`, `contains()`, `mapping() -> &DriveMapping`),
  `VirtualDrive::cleanup_stale(root)`, `VirtualDrive::current(root)`; `DriveMapping { letter,
  host_root }` is the pure translation (`to_drive`, `to_host`, `map_or_keep`,
  `listable_ancestors`, `nt_target`); `map_any`/`host_any`/`mapping_for` translate across several
  independent roots (most specific root wins). `GrantAccess::ListOnly` (non-inherited
  list/traverse). `SpawnReport::virtual_drive`, `SpawnReport::extra_drives`.
- `SandboxEvent`: `ProcessCreated`, `ChildProcessBlocked`, `ProcessExited`, `AbnormalExit`, `MemoryLimitExceeded`, `AllProcessesExited`, `Other`.
- `SandboxError`: `InvalidPlan`, `Unsupported`, `CommandLineTooLong`, `Os`, `AclFailed`, `AppContainerFailed { stage, profile, code, detail }`, `Io`.
  Technical English `Display`; `SandboxError` and `SandboxEvent` implement `hermes_core::Localize`
  (Fluent ids `sandbox-*` in `locales/en-US` and `locales/pt-BR`, same ids, checked by a unit test).
- `SpawnOptions::stdin_pipe` → `GameProcess::take_stdin()` (`ProcessInput`, tokio `AsyncWrite`); `GameProcess::resource_usage()` → `ResourceUsage { cpu_time, working_set_bytes, private_bytes }` (`GetProcessTimes` + `GetProcessMemoryInfo`; Linux `/proc`).
- `SpawnOptions::allow_inbound` grants `internetClientServer` + `privateNetworkClientServer` (listening servers, see "Servers on this PC").
- Servers on this PC: `loopback_exempt_for(&SandboxPolicy)` (Allow + network "Allow all" + isolated);
  `Sandbox::spawn` syncs the container's loopback exemption with it and reports
  `SpawnReport::loopback: LoopbackStatus { NotApplicable, Exempt, Blocked, Failed { code } }`.
  Windows: `set_loopback_exemption(&InstanceId, bool)` (e.g. on instance deletion) and
  `is_loopback_exempt(&InstanceId)`.
- `Capability { InternetClient, InternetClientServer, PrivateNetworkClientServer, Microphone }` and
  `capabilities_for(&SandboxPolicy, &SpawnOptions)`: network capabilities per `NetworkPolicy`
  (+ LAN), `microphone` only for `Permission::Allow` (`Ask`/`Deny` grant nothing). The microphone
  SID is derived with `DeriveCapabilitySidsFromName`. `GameProcess::token_capabilities()` reads
  the capability SIDs back from the process token; Windows: `capability_sid_string(Capability)`.
  **Measured:** Windows does not enforce `microphone` for unpackaged AppContainers (capture works
  without it); the desktop-apps microphone privacy switch is the only gate
  (`tests/microphone_wasapi.rs`, ignored: needs a microphone).
- `appcontainer_name(&InstanceId)` -> `HermesClient.<instance-id>` (truncated + FNV-1a hash if > 64 chars).
- Windows only: `revoke_ledger(path)`, `delete_appcontainer_profile(&InstanceId)`,
  `remove_legacy_window_station_grants(&[InstanceId])` (call at startup, see step 4 below).
- `AclLedger`, `AclGrant`, `GrantAccess`, `windows_mitigations(block_low_label_images)`,
  `blocks_low_label_images_by_default(profile)`, `SpawnOptions::{blocks_low_label_images, mitigations}(profile)`,
  `SpawnReport::low_label_images_blocked`.

## Virtual drive (architecture decision A)

JDK 24+ (`java.security` is loaded through `toRealPath()`) and Fabric/mods call
`Path.toRealPath()`, which runs `FindFirstFile` on every path component and therefore needs
*list* rights on every ancestor; an AppContainer cannot list `C:\` or `C:\Users\<user>`. So
while a sandboxed game runs, the Hermes data root is mapped to a drive letter and the whole
`LaunchPlan` (Java, libraries, assets, natives, gameDir, tmpdir) uses paths on that drive.

- `VirtualDrive::acquire(root)`: canonicalizes the root, reuses this process' mapping
  (reference count per root) or an existing mapping to the same folder (stale one from a crashed
  run, adopted), otherwise picks the first free letter from `Z:` down to `D:` (skipping letters in
  `GetLogicalDrives`, letters that `QueryDosDeviceW` resolves, and persistent network drives in
  `HKCU\Network\<letter>`), and calls `DefineDosDeviceW(DDD_NO_BROADCAST_SYSTEM, "Z:", root)`.
  No admin rights: the definition lives in the logon session's DOS device namespace, which the
  AppContainer process shares. The definition is verified after creation (race with another
  process → next letter).
- The guard's `Drop` decrements the count; the last one removes the definition with
  `DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE | DDD_RAW_TARGET_PATH` (only our target).
- `VirtualDrive::cleanup_stale(root)` (call at startup) removes untracked mappings to the root.
- **Ownership across processes.** A `DefineDosDevice` mapping belongs to the logon session, so
  two Hermes processes on the same data root (the app and a test, two app windows) share it.
  Each process that uses a mapping holds a *lease*: a named event
  `Local\HermesClient.vdrive.<logon LUID>.<letter>.<FNV-1a of the NT target>`. Neither
  `cleanup_stale` nor the last guard of a process removes a mapping whose lease another process
  still holds; a mapping another process leases is shared (adopted), not redefined. Kernel
  objects live while some process has a handle to them and Windows closes the handles of a
  process that exits or crashes, so a crashed launcher never leaves a lease behind and PID reuse
  cannot fake ownership (nothing is keyed by PID). Map/lease and unlease/unmap/cleanup are
  serialized across processes by the named mutex `Local\HermesClient.vdrive-lock.<logon LUID>`
  (an abandoned mutex is taken over). The game needs no lease of its own: it lives in the
  launcher's kill-on-close Job Object. If the lock cannot be taken on release, the mapping is
  left in place (the safe side) for the next `cleanup_stale`/`acquire`.
- **DOS device link query.** `GetVolumeInformationW("Z:\")` on such a drive needs to query
  the `\??\Z:` symbolic link object, which its default DACL denies to AppContainers; inside the
  container it failed with `ERROR_DIR_NOT_ROOT` ("The directory is not a subdirectory of the root
  directory"), which broke every `java.io.File.createTempFile` on the drive on JDK 21.0.2+ (JNA
  native extraction). `spawn` grants the container SID `SYMBOLIC_LINK_QUERY` on the link of every
  drive in `SpawnOptions::drives()` (`windows::vdrive::allow_query`, idempotent, not fatal, gone
  with the mapping; it only reveals the drive's target path). Test:
  `appcontainer_gets_volume_information_of_the_drive`.
- `SpawnOptions::virtual_drive`: grants are translated back to **host** paths (the ACL ledger
  stays valid after the drive is gone), and the container SID gets `GrantAccess::ListOnly`
  (read+execute on *this folder only*, never inherited) on the root and every folder between it
  and each granted path (e.g. `root`, `root\instances`, `root\instances\<id>`). Sibling folders
  stay unreadable; only their names are visible.
- Cost: a drive letter is visible in the session while a game runs (Explorer is not notified).
  Elevated processes do not see it (different logon session LUID).
- **Several independent roots.** `acquire` keeps one entry per canonical root (one letter each,
  own reference count); a new root never gets a letter this process already maps (the letters
  of the other entries are passed to the OS mapper as reserved, on top of the in-use checks).
  The bookkeeping (`Registry`) is pure and unit-tested with a fake mapper.
- **System JDK home drive** (`SpawnOptions::extra_drives`). A system JDK 24+ (e.g.
  `C:\Program Files\Java\jdk-25`) gets its *own* drive whose root is the JDK folder
  (`X:\bin\javaw.exe`). `toRealPath()` on `X:\conf\security\java.security` then only lists the
  JDK folder and its subfolders, which `ALL APPLICATION PACKAGES` may read under `Program Files`
  (checked with `icacls`: inherited `(RX)` + `(OI)(CI)(IO)(GR,GE)` on `C:\Program Files\Java`
  and every JDK folder), so **no ACL is written there** (and none could be without admin).
  Grants on extra drives are translated back to host paths like the data-root drive; the Java
  home grant is a no-op because the existing ACE already covers it. A JDK in a user folder
  (e.g. `%USERPROFILE%\.jdks`) gets a normal read grant on its home and nothing above it.
  Quirk: the Java launcher derives `java.home` by stripping `\bin\java.exe`, so it reports the
  bare `X:` (drive-relative); it resolves to `X:\` because the process never sets a current
  directory on that drive (Java cannot `chdir`), and every probe below works.

## What `Sandbox::spawn` does on Windows

1. Validates the plan (absolute paths, no NULs, env names, case-insensitive duplicates, 32767-char
   command-line limit). Arguments go through `Arg::expose()` only when building the command line;
   logs use `LaunchPlan::display_command()` (secrets masked). Errors never include argument values.
2. **Job Object, always** (also for `Off`): `KILL_ON_JOB_CLOSE`, `DIE_ON_UNHANDLED_EXCEPTION`;
   `ACTIVE_PROCESS = 1` when `allow_child_processes == false`; `JOB_MEMORY` when
   `memory_limit_mb` is set; completion port -> `SandboxEvent` thread.
   UI restrictions (not in `Off`): `GLOBALATOMS`, `DESKTOP`, `EXITWINDOWS`, `SYSTEMPARAMETERS`;
   `Strict` adds `DISPLAYSETTINGS`; `HANDLES` plus clipboard read/write blocked in `Strict` or
   when `clipboard == Deny`. `HANDLES` alone makes `GetClipboardData` fail
   (`ERROR_INVALID_HANDLE`), which broke pasting into the game (`tests/clipboard.rs`).
3. **AppContainer** (`Balanced`/`Strict`): `CreateAppContainerProfile` or, if it exists,
   `DeriveAppContainerSidFromAppContainerName` (`HermesClient.<instance-id>`; note the design doc
   says `Hermes.Instance.<uuid>`, the task spec's name was used). Capabilities: `internetClient`
   for `AllowAll`, plus `privateNetworkClientServer` only with `SpawnOptions::allow_lan`; none for
   `Blocked`. LPAC only with `experimental_lpac`.
4. **ACLs** to the container SID: read/write on `plan.fs.read_write`, read/execute on
   `plan.fs.read_only`, the Java home (parent of `bin/`) and `cwd` if not covered, plus
   `policy.extra_mounts` host paths. Idempotent: the DACL is read first and nothing is written if an
   allow ACE for the SID (or `ALL APPLICATION PACKAGES`, outside LPAC) already covers the access,
   inheritably for directories. So `C:\Program Files\Java` is never touched. Every change is
   returned in `SpawnReport::acl_grants` and merged into the JSON ledger (`acl_ledger`);
   `revoke_ledger` removes the SID's explicit ACEs (and the Low label if we set it).
   **Mouse capture:** `ClipCursor` and `SetCursorPos` need `WINSTA_WRITEATTRIBUTES` on the
   window station, which `WinSta0` grants only to the logon SID, so inside the AppContainer both
   failed with `ERROR_ACCESS_DENIED` and the captured (hidden) cursor left the game window
   (GLFW/LWJGL 3 and LWJGL 2 confine it with `ClipCursor` and re-centre it with `SetCursorPos`).
   No `JOB_OBJECT_UILIMIT_*` flag is involved (each one alone, measured). `spawn` puts the
   Hermes-only capability `hermesClientCursorCapture` (SID from `DeriveCapabilitySidsFromName`,
   listed in `SpawnReport::capabilities`) in the token and grants that capability SID exactly
   `WINSTA_WRITEATTRIBUTES` before `CreateProcessW` (the access is evaluated when the process
   connects to the window station). The ACE is shared and reference-counted: the last
   `GameProcess` dropped removes it (`windows/winsta.rs`).
   **Never an ACE for the container SID:** any `S-1-15-2-*` ACE on `WinSta0` (even a made-up
   SID, first or last, with or without `NP`) makes every Chromium-based app started meanwhile
   (Edge, VS Code, Electron apps) close: the GPU process exits with `0xE0000008` until the
   browser gives up ("GPU process isn't usable") with `0x80000003`. A capability or user SID ACE
   does not (measured with Edge on 26200). 1.1.0 granted the container SID, so other apps closed
   while a game ran. `spawn` removes such a leftover for the instance it starts, and
   `remove_legacy_window_station_grants(&[InstanceId])` (called by the app when it lists the
   instances) for every instance. Checked by `window_station_grants_the_cursor_capability_not_the_container`
   (`tests/cursor_clip.rs`, ignored). The rest of that
   right stays closed by the Job: `SYSTEMPARAMETERS` (`SystemParametersInfo` writes),
   `DISPLAYSETTINGS` (Strict) and the clipboard limits. `SetCursorPos` is also refused (UIPI,
   no error code) while a higher-IL window has the focus; the game only re-centres the cursor
   while its own window is focused. Measured by `tests/cursor_clip.rs` (ignored: interactive
   desktop), window in the foreground: without the ACE Balanced/Strict `ClipCursor` and
   `SetCursorPos` → `0x80070005`; with it both succeed and take effect (`GetClipCursor`,
   `GetCursorPos`), like unsandboxed and `Off`.
5. `CreateProcessW` with `STARTUPINFOEXW`: `HANDLE_LIST` (only NUL stdin + stdout/stderr pipes are
   inherited), `JOB_LIST` (process is in the Job from creation, no race),
   `CHILD_PROCESS_POLICY = RESTRICTED` when children are not allowed, `MITIGATION_POLICY`,
   `SECURITY_CAPABILITIES`, and `ALL_APPLICATION_PACKAGES_POLICY` for LPAC.
   Flags: `CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS`. The environment block is built **only**
   from `plan.env`.
6. ServerList network policy: returns `Unsupported` (fails closed). TODO(F4): WFP filters on
   `FWPM_CONDITION_ALE_PACKAGE_ID` installed by an elevated helper service (docs §5.3/§9.5).

Mitigations (`windows_mitigations(block_low_label_images)`): force-relocate images,
heap-terminate, bottom-up ASLR, high-entropy ASLR, extension-point disable, no remote images and
strict handle checks explicitly **ALWAYS_OFF** (they turned stale-handle bugs in GPU drivers and
native libraries into 0xC0000008 crashes, measured with LWJGL 2) — in every profile — plus **no Low-label images (`IMAGE_LOAD_NO_LOW_LABEL`) in
`Strict` only** (decision 2, see risk 10). `SpawnOptions::block_low_label_images: Option<bool>`
overrides the profile default (`None` = `Strict` on, `Balanced`/`Off` off); the applied value is in
`SpawnReport::low_label_images_blocked`. Either way the game stays inside the AppContainer; the
Balanced profile only lets the process load DLLs it wrote itself (what mods that extract natives
at runtime need). Not used: ACG (JIT), CIG (third-party DLLs), win32k lockdown (window),
font-disable (unvalidated). DEP/SEHOP are implicit on x64.

Linux/macOS: only `Off` (plain `tokio::process` with cleared env, killed on drop, no limits).
`Balanced`/`Strict` return `Unsupported` (F5/F6). Compiles and passes clippy for
`x86_64-unknown-linux-gnu`; not executed on Linux.

## Real test results (Windows 11 Pro 10.0.26200, x64, RTX 5070 Ti)

`cargo test -p hermes-sandbox --lib --tests`: unit + integration tests pass (some ignored: need
`HERMES_E2E=1`, internet or a JDK copy).
Integration tests (`tests/windows_sandbox.rs`) really spawn processes:

| Check | Result |
|---|---|
| `cmd /c echo` in AppContainer (network Blocked) | runs, exit 0, output captured via async pipes |
| Environment | only `plan.env` (no `USERNAME`, `CARGO*`, ...; `cmd.exe` itself adds `COMSPEC`/`PATHEXT`/`PROMPT`). Windows **rewrites** `LOCALAPPDATA`, `TEMP`, `TMP` to `<LOCALAPPDATA>\Packages\<name>\AC[\Temp]` |
| Read `%TEMP%\<other dir>\secret.txt` (not granted) | `Access is denied`; control run with `Off` reads it |
| Write inside a `read_write` grant | works **without** the Low label (AppContainer writes into Medium-labeled folders when the DACL grants its SID) |
| `cmd /c cmd /c echo` (child process) | blocked: "The system cannot execute the specified program." |
| Same with `Off` + `allow_child_processes = false` | blocked as well (CHILD_PROCESS_POLICY acts before the Job limit) |
| `kill()` on a running `ping -n 30` (`Off`, children allowed) | whole Job terminated < 5 s, exit code 1 |
| Early exit (`exit 7`) within `check_startup` | `AppContainerFailed { stage: EarlyExit, code: 7 }` |
| Low label opt-in + ledger + `revoke_ledger` | works; after revocation, writing with a read-only grant fails |
| DLL written by the container itself (`cmd /c copy` of `version.dll` → `icacls` shows `Low Mandatory Level`), loaded with `regsvr32 /s` in the container | **Balanced: loads** (exit 4 = no `DllRegisterServer`); **Strict: refused** (exit 3 = `LoadLibrary` failed); a launcher-written (Medium) copy loads under Strict (`low_label_dll_loads_in_balanced_and_is_refused_in_strict`) |
| `java -version` in AppContainer with all mitigations | **OK for all 9 runtimes installed**: Oracle JDK 8u202, JRE 8u202, JRE 8u431, JDK 11, 17, 21, 23, 25, Microsoft OpenJDK 11 |
| Java probe (`java Probe.java`, JDK 11/17/21/23): read secret, write instance, `createTempFile`, `ProcessBuilder`, socket to 1.1.1.1:443 | read **denied**, write **ok**, temp file **ok** (with `-Djava.io.tmpdir`), process **denied**, network **fails** when Blocked and **connects** with AllowAll (ignored test, needs internet) |
| `Path.toRealPath()` on the instance dir (all JDKs) | **fails** with `AccessDeniedException` |
| JDK 25 probe | **fails**: `InternalError: Error loading java.security file` (see risks) |
| JDK 25 from a **copy** under a `subst` drive whose root the container may list (ignored test) | **works** (temp file, SecureRandom, everything above) |

Virtual drive (`tests/virtual_drive.rs`, 4 run by default + 1 ignored + 1 ignored helper; unit
tests in `src/windows/vdrive.rs` for leases, the lock and cleanup with a real child process):

| Check | Result |
|---|---|
| Acquire twice → same letter; drop one → still mapped; drop both → removed | OK |
| Stale `subst` mapping to the root → adopted by `acquire` and removed with the last guard; `cleanup_stale` removes untracked ones and leaves tracked roots alone | OK |
| Another live process (this test binary re-executed) holds the drive → `cleanup_stale` keeps it; `acquire` adopts it and dropping our guard keeps it; after the other process is killed, `cleanup_stale` removes it | OK |
| Lease held through a child process: alive → in use; killed → gone; new processes (any PID) own nothing; abandoned lock is taken over | OK |
| `cmd /c dir Z:\ & dir Z:\instances & type Z:\instances\other\secret.txt` in the AppContainer | root and `instances` listed (ListOnly), sibling instance content **denied**; ledger has host paths only |
| JDK 25 (copy inside the data root) via `Z:` in the AppContainer (ignored test) | `java -version` OK; `toRealPath()` → `Z:\instances\vd-jdk25-1\.minecraft` and `Z:\instances\vd-jdk25-1` **OK**; temp file and `SecureRandom` OK |
| Same probe: `Files.isWritable()` on a writable dir/file | **false** (see risks: JDK limitation); `ZipFileSystem` opens read-only |

System JDK home drive (`tests/java_home_drive.rs`, ignored, `HERMES_E2E=1`; JDKs ≥ 24 found
under `Program Files`, extra homes via `HERMES_JDK_HOMES`). Data root on one letter, JDK home on
another, AppContainer, network Blocked:

| JDK | `java -version` | `java.security` / `SecureRandom` / TLS `SSLContext.getDefault()` | `toRealPath()` game dir, instance dir, `java.security` | temp file | preflight `-XshowSettings:security:properties` |
|---|---|---|---|---|---|
| Temurin 25.0.1 (`C:\Program Files\Java\jdk-25`) via its own drive | OK | OK / OK / OK (31 suites) | OK (`Z:\instances\...`, `Y:\conf\security\java.security`) | OK | exit 0 |
| Same JDK from its host path (control) | — | — | — | — | exit 1, `InternalError: Error loading java.security file` |

No ACL grant was written outside the temporary data root. This machine has no other JDK ≥ 24
(discovery: Oracle 8/11/17/21/23, Microsoft 11/21, OpenJDK 23 in `~\.jdks`), so JDK 24 and
other vendors (Adoptium/Zulu/Corretto folders) were not run; they use the same layout and the
same inherited `Program Files` ACEs.

Real Minecraft launches through `hermes-launch` (offline account, Balanced, virtual drive):
see `crates/hermes-launch/README.md`. Summary: vanilla 1.21.1, 26.3 (Java 25), 1.12.2 (Java 8,
LWJGL 2) and Forge 1.20.1 reach the title screen with OpenGL on the NVIDIA driver
(`Using graphics device: NVIDIA GeForce RTX 5070 Ti`) and OpenAL audio on the real device;
with the writability shim (risk 9) Fabric 1.21.1, Quilt 1.21.1, Fabric 26.3 and Fabric 1.16.5
(Java 8u51) do too.

Not tested yet: LPAC, Strict/ServerList, exFAT/GDI/keyboard canaries, AMD/Intel GPUs alone.

Practical findings that shaped the code:

- `CreateProcessW` with `SECURITY_CAPABILITIES` fails with `ERROR_ENVVAR_NOT_FOUND` if
  `LOCALAPPDATA` is missing from the environment. `spawn` now rejects such plans with
  `InvalidPlan`. `hermes-launch` must set `LOCALAPPDATA` (inside the instance) and pass
  `-Djava.io.tmpdir` explicitly, because Windows overrides `TEMP`/`TMP`.
- With `CREATE_NO_WINDOW`, console programs (`java.exe`, `cmd.exe`) died with
  `STATUS_DLL_INIT_FAILED` (0xC0000142): the console host (`conhost.exe`) counts as a second
  process in the Job (`ActiveProcessLimit = 1`). `DETACHED_PROCESS` (no console) fixes it.
- The Low integrity label is unnecessary for writes, so `label_read_write_low` defaults to `false`
  (it would also let any Low-IL process of the user write there and block loading natives from those
  folders under the `IMAGE_LOAD_NO_LOW_LABEL` mitigation).
- With CHILD_PROCESS_POLICY active, `ChildProcessBlocked` (Job `ACTIVE_PROCESS_LIMIT`) is not
  emitted: creation is rejected before it reaches the Job. The Job limit is a second layer.

## Risks and open issues

1. **`toRealPath()` in AppContainer — solved by the virtual drive (decision A, validated),
   also for system JDK 24+ through a second drive mapped to the JDK home (validated with
   Temurin 25 from `Program Files`).**
   Original analysis kept for reference. The JDK's Windows `toRealPath`
   (`WindowsLinkSupport.getRealPath`) calls `FindFirstFile` on every path component, which needs
   *list* rights on every ancestor directory. An AppContainer cannot list `C:\` (nor
   `C:\Users\<user>`) on a default install. Consequences measured here: any `toRealPath` on the
   instance folder fails (Fabric Loader and many mods call it), and **JDK 24+ cannot even initialise
   `java.security`** (it loads `conf/security/java.security` through `toRealPath`), so TLS,
   `SecureRandom` and `createTempFile` break. Candidate fixes, to decide in F0:
   a) expose the Hermes data root (runtimes + instances) through a per-user drive letter
      (`DefineDosDevice`/`subst`) whose root is a folder we control and grant listing on —
      verified to work for JDK 25 with a **copied** runtime (a junction to Program Files fails at
      `GetFinalPathNameByHandle`); costs a visible drive letter;
   b) a one-time elevated step granting "list folder, this folder only" to a custom capability SID on
      `C:\`, `C:\Users`, the profile folder, etc. (leaks folder *names*, not contents);
   c) fall back to the restricted-token level (N1) for such workloads.
   Until then, Balanced works for vanilla-style launches on JDK ≤ 23 but should be considered
   **not production-ready**.
2. **Restricted token + Low IL fallback (N1): not implemented.** TODO: `CreateRestrictedToken`
   (`DISABLE_MAX_PRIVILEGE`, restricting SIDs `Everyone`/`Users`/`RESTRICTED`/logon SID + an
   instance SID — the AppContainer SID could be reused so the same ACL grants apply), Low IL via
   `SetTokenInformation(TokenIntegrityLevel)`, `CreateProcessAsUserW` with the same attribute list.
   No network isolation at that level. `check_startup` already returns a typed error so the UI can
   offer it explicitly; nothing falls back silently.
3. **GPU/OpenGL**: validated on NVIDIA (RTX 5070 Ti, driver 32.0.16.2101) with real Minecraft
   launches (OpenGL 3.3 core context, OpenAL/WASAPI audio). AMD/Intel not validated alone (this
   machine also has an AMD iGPU, unused by the game).
   Original note: It is the main
   reason for the fallback in (2).
4. **`HANDLES` UI restriction** breaks pasting (measured) and may break IMEs/overlays; only
   applied with the clipboard limits.
5. **`extra_mounts`**: only the host path is granted; projecting `game_path` into the gameDir
   (junction) is TODO.
6. ACL propagation on large trees is slow; grants are skipped when already present, but the first
   grant on a big `libraries/` tree will take time. Shared folders should eventually use a custom
   capability SID (`DeriveCapabilitySidsFromName`), not per-instance ACEs (docs §2.1.5).
7. Tests leave AppContainer profiles named `HermesClient.hermes-test-*` registered for the user
   (harmless; reused on the next run).
8. Linux/macOS have no isolation yet.
9. **`Files.isWritable()` is always `false` inside the AppContainer (JDK limitation, found in F0) —
   solved by the launcher's writability shim (`hermes-launch`, `java-shim/`, decision 1).**
   `WindowsFileSystemProvider.checkAccess(WRITE)` runs `AccessCheck` on a security descriptor
   read with DACL/owner/group only; without the label Windows assumes the default Medium
   mandatory label, and the Low-IL AppContainer token fails the no-write-up check, although real
   writes succeed (`isExecutable` passes, `checkAccess(WRITE)` throws). The explicit Low label
   does not help (the JDK never reads it). Consequence: `jdk.zipfs` opens existing/created jars
   **read-only**, which breaks Fabric Loader's game-jar remapping on obfuscated versions
   (≤ 1.21.x): `IOException: the jar file ...client-intermediary.jar.tmp can't be written`.
   Chosen fix (a): a launcher-owned default `FileSystemProvider`
   (`-Djava.nio.file.spi.DefaultFileSystemProvider`, read by `FileSystems` since Java 7 — so
   Java 8 works too; jar on `-Xbootclasspath/a`) whose `checkAccess(WRITE)` performs a real
   open/create when the platform says no. Validated in this AppContainer on Java 8u51, 17, 21,
   25 and Temurin 25, and with real Fabric 1.21.1 / Quilt 1.21.1 / Fabric 26.3 launches; see
   `crates/hermes-launch/README.md`. Java 8u51 additionally cannot evaluate the check at all on
   the virtual drive (`FileSystemException: The directory is not a subdirectory of the root
   directory`); the shim answers READ/WRITE by real opens there. `java.io.File.canWrite()` only
   checks the read-only attribute and was never affected. Rejected alternatives: (b) pre-produce
   Fabric's `remappedJars` outside the sandbox (loader-version specific, Quilt differs);
   (c) the N1 level at Medium IL.
10. **Natives and the `IMAGE_LOAD_NO_LOW_LABEL` mitigation — decided per profile: on in Strict,
    off in Balanced** (validated by `low_label_dll_loads_in_balanced_and_is_refused_in_strict`).
    Files written by the game are Low-labelled and, under Strict, cannot be loaded as DLLs. LWJGL 3 normally extracts its natives itself
    (and test-loads a copy to validate the folder), so `hermes-launch` pre-extracts natives,
    keeps the `natives-*` jars off the classpath and passes `-Dorg.lwjgl.librarypath`. Mods that
    extract natives at runtime (sqlite-jdbc, voice chat codecs...) will fail to load them under
    this mitigation, so they need Balanced. Balanced still keeps `natives/` read-only, so the
    launcher-extracted LWJGL/JNA DLLs cannot be replaced by the game.
11. **WMI/PDH (oshi)** queries are denied inside the AppContainer (`Win32_Processor`,
    `Win32_PhysicalMemory`, Perflib registry): harmless warnings, missing data in crash reports.

## Servers on this PC (loopback)

AppContainer network isolation treats **every address of the PC itself** as loopback:
`127.0.0.1`, `::1`, the PC's LAN address and Hyper-V/WSL/Docker adapters, in both directions. The
network capabilities do not lift it; only the firewall's loopback exemption list does
(`NetworkIsolationGetAppContainerConfig` / `NetworkIsolationSetAppContainerConfig`, the list
`CheckNetIsolation LoopbackExempt` edits). `windows/loopback.rs` edits it read-modify-write (the
Set call replaces the whole list; other apps' entries are kept).

**Measured on Windows 11 26200** (`tests/server_io.rs`, ignored tests, JDK 21):

- Without the exemption a sandboxed client cannot reach a listener of this PC over `127.0.0.1`
  nor the LAN address (timeouts).
- With it (`loopback_permission_lets_sandboxed_client_reach_this_pc`) both connect, even without
  `privateNetworkClientServer`. Adding/removing the exemption of the user's own profile needs
  **no elevation** (Medium IL, admin group deny-only; a true standard account is not verified:
  a failure is reported as `LoopbackStatus::Failed` and the game still starts).
- The exemption is **outbound only**: with `allow_inbound` (`internetClientServer` +
  `privateNetworkClientServer`) and the exemption, a sandboxed listener on `0.0.0.0` is still
  unreachable from this PC (`inbound_listener_reachability`). Inbound loopback needs
  `CheckNetIsolation LoopbackExempt -is` (a debug mode that lasts while the tool runs), which
  Hermes does not use. Remote machines can connect once a firewall rule allows the port. Hence
  local servers run JobOnly by default, and isolated local servers get no exemption.

Policy: `SandboxPolicy::loopback` is Allow in Balanced, Deny in Strict (see
`docs/02-sandbox.md` §5.3.2). The exemption also opens other local services (databases, dev
servers, local RPC endpoints) to the game, which is why Strict denies it.
