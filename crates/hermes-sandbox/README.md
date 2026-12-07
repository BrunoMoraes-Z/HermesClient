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

- `SpawnOptions { allow_lan, experimental_lpac, process_mitigations, grant_java_home, label_read_write_low, acl_ledger }`.
- `SandboxEvent`: `ProcessCreated`, `ChildProcessBlocked`, `ProcessExited`, `AbnormalExit`, `MemoryLimitExceeded`, `AllProcessesExited`, `Other`.
- `SandboxError`: `InvalidPlan`, `Unsupported`, `CommandLineTooLong`, `Os`, `AclFailed`, `AppContainerFailed { stage, profile, code, detail }`, `Io`.
  Technical English `Display`; `SandboxError` and `SandboxEvent` implement `hermes_core::Localize`
  (Fluent ids `sandbox-*` in `locales/en-US` and `locales/pt-BR`, same ids, checked by a unit test).
- `appcontainer_name(&InstanceId)` -> `HermesClient.<instance-id>` (truncated + FNV-1a hash if > 64 chars).
- Windows only: `revoke_ledger(path)`, `delete_appcontainer_profile(&InstanceId)`.
- `AclLedger`, `AclGrant`, `GrantAccess`, `windows_mitigations()`.

## What `Sandbox::spawn` does on Windows

1. Validates the plan (absolute paths, no NULs, env names, case-insensitive duplicates, 32767-char
   command-line limit). Arguments go through `Arg::expose()` only when building the command line;
   logs use `LaunchPlan::display_command()` (secrets masked). Errors never include argument values.
2. **Job Object, always** (also for `Off`): `KILL_ON_JOB_CLOSE`, `DIE_ON_UNHANDLED_EXCEPTION`;
   `ACTIVE_PROCESS = 1` when `allow_child_processes == false`; `JOB_MEMORY` when
   `memory_limit_mb` is set; completion port -> `SandboxEvent` thread.
   UI restrictions (not in `Off`): `HANDLES`, `GLOBALATOMS`, `DESKTOP`, `EXITWINDOWS`,
   `SYSTEMPARAMETERS`; `Strict` adds `DISPLAYSETTINGS`; clipboard read/write blocked in `Strict` or
   when `clipboard == Deny`.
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
5. `CreateProcessW` with `STARTUPINFOEXW`: `HANDLE_LIST` (only NUL stdin + stdout/stderr pipes are
   inherited), `JOB_LIST` (process is in the Job from creation, no race),
   `CHILD_PROCESS_POLICY = RESTRICTED` when children are not allowed, `MITIGATION_POLICY`,
   `SECURITY_CAPABILITIES`, and `ALL_APPLICATION_PACKAGES_POLICY` for LPAC.
   Flags: `CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS`. The environment block is built **only**
   from `plan.env`.
6. ServerList network policy: returns `Unsupported` (fails closed). TODO(F4): WFP filters on
   `FWPM_CONDITION_ALE_PACKAGE_ID` installed by an elevated helper service (docs §5.3/§9.5).

Mitigations (`windows_mitigations()`): force-relocate images, heap-terminate, bottom-up ASLR,
high-entropy ASLR, strict handle checks, extension-point disable, no remote images, no Low-label
images. Not used: ACG (JIT), CIG (third-party DLLs), win32k lockdown (window), font-disable
(unvalidated). DEP/SEHOP are implicit on x64.

Linux/macOS: only `Off` (plain `tokio::process` with cleared env, killed on drop, no limits).
`Balanced`/`Strict` return `Unsupported` (F5/F6). Compiles and passes clippy for
`x86_64-unknown-linux-gnu`; not executed on Linux.

## Real test results (Windows 11 Pro 10.0.26200, x64, RTX 5070 Ti)

`cargo test -p hermes-sandbox --lib --tests`: 9 unit + 13 integration tests pass, 2 ignored.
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
| `java -version` in AppContainer with all mitigations | **OK for all 9 runtimes installed**: Oracle JDK 8u202, JRE 8u202, JRE 8u431, JDK 11, 17, 21, 23, 25, Microsoft OpenJDK 11 |
| Java probe (`java Probe.java`, JDK 11/17/21/23): read secret, write instance, `createTempFile`, `ProcessBuilder`, socket to 1.1.1.1:443 | read **denied**, write **ok**, temp file **ok** (with `-Djava.io.tmpdir`), process **denied**, network **fails** when Blocked and **connects** with AllowAll (ignored test, needs internet) |
| `Path.toRealPath()` on the instance dir (all JDKs) | **fails** with `AccessDeniedException` |
| JDK 25 probe | **fails**: `InternalError: Error loading java.security file` (see risks) |
| JDK 25 from a **copy** under a `subst` drive whose root the container may list (ignored test) | **works** (temp file, SecureRandom, everything above) |

Not tested yet: OpenGL/GLFW window, LWJGL, audio, Minecraft itself, LPAC, exFAT/GDI/keyboard canaries.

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

1. **`toRealPath()` in AppContainer (critical for F0).** The JDK's Windows `toRealPath`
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
3. **GPU/OpenGL** inside the AppContainer is still unvalidated (no LWJGL test yet). It is the main
   reason for the fallback in (2).
4. **`HANDLES` UI restriction** may break IMEs/overlays (unvalidated with a real window).
5. **`extra_mounts`**: only the host path is granted; projecting `game_path` into the gameDir
   (junction) is TODO.
6. ACL propagation on large trees is slow; grants are skipped when already present, but the first
   grant on a big `libraries/` tree will take time. Shared folders should eventually use a custom
   capability SID (`DeriveCapabilitySidsFromName`), not per-instance ACEs (docs §2.1.5).
7. Tests leave AppContainer profiles named `HermesClient.hermes-test-*` registered for the user
   (harmless; reused on the next run).
8. Linux/macOS have no isolation yet.
