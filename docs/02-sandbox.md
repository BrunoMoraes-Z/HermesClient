# 02 — Instance sandbox

> **Status:** technical draft v0.2. Phase F1 (Windows: Job Object + AppContainer, Allow/Block network) is implemented in `crates/hermes-sandbox`; the real test results are in §2.7 and the data-root decision in §2.8.
> **Scope:** isolation of the game process (JVM + mods) on Windows (priority), Linux and macOS; broker/IPC; network policy; defense in depth; tokens; UX; implementation plan.
> **Convention:** items marked **[to be validated with a prototype]** are plausible hypotheses, based on documentation or precedent, that we have not yet verified on real hardware. No final decision should rest on them without a spike. Items already measured by the prototype say so explicitly and point to §2.7.

---

## Contents

1. [Threat model](#1-threat-model)
2. [Windows](#2-windows-primary-platform)
3. [Linux](#3-linux)
4. [macOS](#4-macos)
5. [Broker, IPC and network policy](#5-broker-ipc-and-network-policy)
6. [Defense in depth outside the sandbox](#6-defense-in-depth-outside-the-sandbox)
7. [Session tokens](#7-session-tokens)
8. [Permission and report UX](#8-permission-and-report-ux)
9. [Implementation plan, tests, risks and open decisions](#9-implementation-plan-tests-risks-and-open-decisions)
10. [References](#10-references)

---

## 1. Threat model

### 1.1 Core premise

**All code running inside the game process is potentially hostile.** This includes Minecraft itself (the official client, which is trusted but may have vulnerabilities exploitable by servers), the mod loader (Forge/NeoForge/Fabric/Quilt), every mod, the native libraries they bundle (JNI), modpack scripts (KubeJS, CraftTweaker, etc.) and anything a server manages to execute through a vulnerability.

The sandbox does not try to tell "good" code from "bad" code inside the JVM. Java's own mechanisms (SecurityManager, agents, ClassLoaders) **are not a security boundary**: the SecurityManager was deprecated (JEP 411) and permanently disabled in JDK 24 (JEP 486), and any mod can load a native DLL/.so and make direct syscalls. The security boundary is the **operating system**.

### 1.2 Protected assets

| Asset | Concrete example | Why it matters |
|---|---|---|
| User's personal files | `Documents`, `Downloads`, `Desktop`, other drives, project folders | Exfiltration, ransomware, extortion |
| Browser data | Cookies, saved logins, `Local State` (Chromium cookie key), Firefox profiles | Session theft (bypasses 2FA), email and bank accounts |
| Application tokens | Discord (`leveldb` in `%APPDATA%\discord`), Telegram (`tdata`), Steam (`ssfn`, `config.vdf`), Epic | Account resale, scam propagation |
| Cryptocurrency wallets | Exodus, Electrum, extensions such as MetaMask (inside the browser profile) | Direct financial loss |
| **Hermes's own credentials** | Microsoft/MSA refresh token, Xbox/XSTS tokens, account cache | Takeover of the Microsoft/Minecraft account |
| Other launchers' credentials | Prism/PolyMC `accounts.json`, official launcher `launcher_accounts.json`, Feather, Lunar, Technic | fractureiser targeted exactly these |
| Other Hermes instances | Mods, saves and configs of another instance | Lateral spread (infecting other jars), loss of saves |
| Integrity of the instance itself | `mods/`, `libraries/`, Java runtime | Persistence: malware infects jars and re-runs on every launch |
| System integrity | Registry `Run` keys, Startup folder, scheduled tasks, systemd user services, `LaunchAgents` | Persistence outside the game |
| Real-time privacy | Keyboard (keylogging), screen, microphone, clipboard | Espionage, swapping wallet addresses in the clipboard |
| Local network | Router, NAS, printers, services on `localhost` (e.g. Discord RPC at `127.0.0.1:6463`, admin panels) | Pivoting, local SSRF |

### 1.3 Adversaries and real-world vectors

| Vector | Real case | What it did | Implication for Hermes |
|---|---|---|---|
| **Legitimate mod compromised at the source** | **fractureiser** (Jun 2023): CurseForge/Bukkit accounts compromised; jars of popular mods republished with a backdoor | *Stage 0* injected into the static initializer of the mod's main class: `URLClassLoader` pointing at a hard-coded IP, strings obfuscated as `new String(new byte[]{...})`, loaded the `Utility` class and called `run`. *Stage 1* persisted via `HKCU\...\CurrentVersion\Run` or the Startup folder (Windows) and systemd units (Linux). *Stage 3* stole tokens from launchers (official, PolyMC/Prism, Technic, Feather, LabyMod), Credential Manager, Discord tokens, browser cookies/logins, wallets; swapped crypto addresses in the clipboard; infected **every mod/plugin jar it could find** on disk; detected Windows Sandbox via the `WDAGUtilityAccount` user and tried to escape via malicious shortcuts in the clipboard. | The file sandbox is the most important control. Hashing against Modrinth/CurseForge does **not** catch this case (the published file was the infected one), but post-incident blocklists and the static scanner do. The clipboard is an escape vector. |
| **Fake mod / "cheat" with a stealer** | **Stargazers Ghost Network** (Check Point, Jun 2025): fake mods hosted on GitHub with fake stars ("Oringo", "Taunahi", "Skyblock Extras", "Polar Client") | Java loader → Java stealer → third-stage .NET stealer; anti-VM/anti-analysis checks; targets: Minecraft and Discord tokens, Telegram, browsers, VPN, wallets. ~1,500 estimated victims; loader undetected by AVs at launch. | Antivirus is not enough. The 3rd stage is a **.NET executable**: blocking child-process creation and writes outside the instance breaks the chain. A blocked network prevents downloading the 2nd stage. |
| **Session stealers in "Skyblock" mods** | Recurring family (2020–present) of Hypixel mods that send the session token to Discord webhooks | Read `--accessToken` from the process/memory and exfiltrate over HTTPS | The token passed to the game **is** stealable from inside the process (see §7). Per-instance network policy reduces exfiltration. |
| **Network RCE in a legitimate mod** | **BleedingPipe** (Jul 2023): mods (EnderCore, LogisticsPipes, BDLib, Smart Moving, etc.) used `ObjectInputStream` on network packets | A malicious server (or client, against a server) executes arbitrary code through deserialization | Even with 100% "clean" jars, the game can be taken over remotely. Only the OS sandbox contains this. |
| **RCE in the game itself/libraries** | **Log4Shell** (CVE-2021-44228, Dec 2021): a chat message triggered a JNDI lookup in the client's Log4j | Client RCE from a server | The launcher must apply known mitigations (fixed log4j configs / `-Dlog4j2.formatMsgNoLookups=true` depending on the version) **and** the sandbox contains whatever slips through. |
| **Malicious JVM arguments in modpacks** | Known pattern (not attributed to a specific campaign) | `-XX:OnOutOfMemoryError="cmd /c ..."`, `-XX:OnError=...`, `-javaagent:` pointing at an arbitrary jar, `-Djava.library.path` | Modpack import must **sanitize JVM args** (implemented: `hermes_java::sanitize_jvm_args`, see `04-java-and-instances.md` §3.5); the sandbox must block child processes (`OnError` spawns a child process). |
| **Modpack scripts** | KubeJS/CraftTweaker/Groovy | Arbitrary code outside the jars, in editable text files | The scanner does not cover this well; the sandbox does. Script folders can become persistence inside the instance. |
| **Malicious resource pack (server-sent or manual)** | **Minecraft2Shell** (Nov 2026): a crafted font inside a resource pack exploits FreeType (native font parser) and runs native code on Windows. The server only needs to send the pack; installing and enabling a pack manually also triggers it. Patch status differs between sources (one report says it is fixed with FreeType 2.15.0 in versions 26.1+) **[to be confirmed]**. Related: **TrackPack**, account fingerprinting through the shared server-pack cache (no RCE). | **Native** code inside the game process: bypasses every Java-level protection and the jar scanner. This is exactly the scenario where only the OS sandbox contains the damage (no files outside the instance, no child processes, restricted network). See §6.7 for the specific defenses. |
| **Natives embedded in jars** | Common in legitimate mods (Discord RPC, audio, voice, acceleration) and in malware (fractureiser's `hook.dll` with `retrieveMSACredentials`) | Arbitrary native code | The scanner flags it; the sandbox contains it. |

### 1.4 Security objectives (what the sandbox MUST guarantee)

- **O-1 File confidentiality:** the game process reads nothing outside: the instance folder, the instance's Java runtime (RO), shared libraries/assets (RO), system files needed to run (RO), and extra folders explicitly mounted by the user.
- **O-2 Integrity:** the game does not write outside the instance's writable subfolders. By default `mods/`, `libraries/`, the runtime and `versions/` are **read-only for the game**.
- **O-3 No persistence outside the instance:** no access to `Run` keys, Startup, scheduled tasks, systemd user units, `LaunchAgents`.
- **O-4 No child processes** (by default), and every game process dies when the launcher process exits or the instance is stopped (closing the launcher *window* does not end the process while a game runs: `01-architecture.md` §3.9).
- **O-5 Isolation between instances:** each instance has its own sandbox identity.
- **O-6 Launcher credentials unreachable:** the refresh token and intermediate tokens never enter the sandbox; the OS keyring is not accessible from inside.
- **O-7 Controlled network:** per-instance policy (allow all / server list / block), with LAN and `localhost` blocked by default.
- **O-8 Observability:** detectable violations become events in the sandbox report, as far as each OS allows.

### 1.5 Out of scope (accepted risks)

- Kernel exploits, kernel-mode GPU driver exploits (`dxgkrnl`, WDDM drivers, `nvidia.ko`, `amdgpu`), hypervisor or firmware exploits. The path to the GPU is the largest remaining attack surface and **we cannot remove it** without losing 3D acceleration.
- Side-channel attacks (Spectre and similar, cache timing).
- A user who deliberately disables the sandbox or grants broad access (the system warns but does not prevent it).
- Compromise of the launcher itself through another route (e.g. a tampered Hermes binary; supply chain of our Rust dependencies). Covered in a separate document.
- Exfiltration of **the instance's own data** (saves, configs, `servers.dat`) when the network is open: the game must read and write that data.
- Abuse of the **Minecraft session token** within its validity window when the network is open (mitigated, not eliminated; see §7).
- GPU abuse for mining and local denial-of-service attacks (partially mitigated by Job/cgroup limits).
- In-game phishing (e.g. a fake login screen drawn by a mod). UX mitigation: Hermes **never** asks for credentials inside the game.

---

## 2. Windows (primary platform)

Target: Windows 10 22H2 and Windows 11 (23H2/24H2/25H2), x64 and, in a later phase, ARM64. The user's reference machine is Windows 11 Pro.

### 2.1 Available building blocks

#### 2.1.1 AppContainer

AppContainer is Windows' native sandbox (the same one used by UWP/MSIX apps, legacy Edge and Chromium processes). A process in an AppContainer:

- Has a **package SID** (`S-1-15-2-...`) derived from the profile name; the token runs at **Low integrity**.
- Can only access securable objects (files, registry keys, named objects) whose DACL grants access **to the AppContainer SID**, to a **capability SID** present in the token, or to the `ALL APPLICATION PACKAGES` group (`S-1-15-2-1`). Grants to `Everyone`, `Users` or the user themselves **are not enough**: the access check requires both the user SID **and** the AppContainer SID (or a capability) to be authorized.
- Has no network by default; it only gets network access through capabilities: `internetClient` (`S-1-15-3-1`, outbound internet), `internetClientServer` (`S-1-15-3-2`, also accepts inbound connections) and `privateNetworkClientServer` (`S-1-15-3-3`, home/corporate network). **Loopback is blocked** even with these capabilities: not only `127.0.0.1`/`::1` but **every address of the PC itself** (its LAN IP, Hyper-V/WSL/Docker adapters), in both directions, unless the container SID is in the firewall's loopback exemption list (`CheckNetIsolation LoopbackExempt -a` / `NetworkIsolationSetAppContainerConfig`). Measured on Windows 11 26200 (§5.3.2): changing the exemption of the user's **own** AppContainer profile works **without elevation** (Medium IL, admin group deny-only); the exemption lifts the block for **outbound** connections only.
- Has its own named-object namespace (`\Sessions\N\AppContainerNamedObjects\<SID>`) and its own storage area (`%LOCALAPPDATA%\Packages\<name>\AC\...`, obtained via `GetAppContainerFolderPath`).
- Being Low IL, it is subject to **UIPI**: it cannot send window messages "upwards" nor install hooks (`SetWindowsHookEx`) into Medium IL processes.

Relevant APIs (all documented, in `userenv.h` / `processthreadsapi.h`):

- `CreateAppContainerProfile`, `DeleteAppContainerProfile`, `DeriveAppContainerSidFromAppContainerName`, `GetAppContainerFolderPath`.
- `DeriveCapabilitySidsFromName` (Windows 10+): derives capability SIDs by name, including **custom capabilities** (e.g. `hermesSharedRuntime`). This is the technique Chromium uses with `lpacChromeInstallFiles`: the installer grants read access to the install folder to that capability SID, and sandboxed processes receive the capability.
- Launch: `CreateProcessW` with `EXTENDED_STARTUPINFO_PRESENT` and an attribute list (`InitializeProcThreadAttributeList`/`UpdateProcThreadAttribute`):
  - `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` → `SECURITY_CAPABILITIES { AppContainerSid, Capabilities, CapabilityCount }` structure.
  - `PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY` with `PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT` → makes the process **LPAC**.
  - `PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY` with `PROCESS_CREATION_CHILD_PROCESS_RESTRICTED` → prevents creating child processes.
  - `PROC_THREAD_ATTRIBUTE_JOB_LIST` (Windows 10+) → associates the process with the Job **at creation** (no race from "create suspended, then `AssignProcessToJobObject`").
  - `PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY` → process mitigations (see §2.1.6).
  - `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` → inherit **only** specific handles (e.g. stdout/stderr for log capture).

#### 2.1.2 LPAC (Less Privileged AppContainer)

LPAC (Windows 10 1703+) is an AppContainer that is **not** a member of `ALL APPLICATION PACKAGES`. Consequence: everything Windows grants generically to apps (much of `C:\Windows`, `C:\Program Files`, many `HKLM` keys, COM objects, services) becomes inaccessible; only what is granted to `ALL RESTRICTED APPLICATION PACKAGES` (`S-1-15-2-2`), to the specific SID or to capabilities remains. `lpac*` capabilities unlock specific pieces: Chromium declares, in `sandbox/policy/win/lpac_capability.h`, `lpacPnpNotifications`, `lpacServicesManagement`, `lpacSessionManagement`, `lpacIdentityServices`, `lpacCryptoServices`, `lpacChromeInstallFiles` and `registryRead` (broad registry read).

**Assessment:** LPAC is the strongest level available without virtualization, but it is where GPU drivers are most likely to break (the user-mode driver runs **inside** our process and reads the registry, DriverStore, caches and named objects with the sandbox's permissions). Public evidence: Chromium has had the `GpuAppContainer` and `GpuLPAC` features for the GPU process on Windows for years, and in the version 132 source `GpuAppContainer` is **disabled by default**. Chrome's GPU process on Windows is still sandboxed, but via restricted token + Job, not via AppContainer. Reading: Google does not consider AppContainer/LPAC compatible enough for the GPU path of billions of users. Our case is **harder** than Chrome's, because we use OpenGL (and soon Vulkan) directly through the vendor ICD, not D3D11 via ANGLE.

#### 2.1.3 Restricted tokens and Low integrity

`CreateRestrictedToken` allows: disabling privileges (`DISABLE_MAX_PRIVILEGE`), marking SIDs as *deny-only* and adding **restricting SIDs**. With restricting SIDs, every access check is done **twice** (once with the normal SIDs, once with only the restricting ones), and both must pass. Then `SetTokenInformation(TokenIntegrityLevel)` with `S-1-16-4096` (Low) and `CreateProcessAsUserW`.

Key points:

- **Low integrity alone does not protect confidentiality.** Windows' default policy is *no-write-up*; Low processes can still read Medium objects in most cases. A stealer at Low IL can still read browser cookies. Low IL only helps against writes and via UIPI.
- **A restricted token with well-chosen restricting SIDs protects reads.** User profiles (`C:\Users\<u>`) grant access to `SYSTEM`, `Administrators` and the user. If the restricting list contains only, say, `Everyone`, `Users`, `RESTRICTED` and a **custom instance SID**, the second check fails for the profile and passes for the instance folder, as long as we grant an ACL to that SID. This is essentially the model of Chromium's renderer processes before AppContainer (`USER_LOCKDOWN`/`USER_LIMITED` levels), and it is what **Codex (OpenAI) adopted in 2025** for its Windows sandbox (*write-restricted* tokens + dedicated local users + firewall rules). **[to be validated with a prototype]**: which restricting SIDs keep the graphics subsystem (`win32k`, DWM, OpenGL ICD) working. With `USER_LOCKDOWN` there is no way to create a window; we will need something close to `USER_LIMITED` plus the instance SID.
- Advantage over AppContainer: the graphics path is exactly that of an ordinary desktop process (fewer driver surprises). Disadvantage: **no native network isolation** (a restricted token is not a firewall rule target; Codex needed separate local users precisely for that) and the model is easier to get wrong (many legacy DACLs grant `Everyone`/`Users`; with restricting SIDs those objects remain accessible).

#### 2.1.4 Job Objects

Applied at **every** level (including "Off"). Configuration (implemented in F1, see §2.7):

| Limit | API/flag | Use in Hermes |
|---|---|---|
| Kill-on-close | `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` | The launcher holds the only Job handle; if the launcher dies, the whole game dies. Also implements "Stop instance". |
| Process limit | `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` = 1 | Together with `PROCESS_CREATION_CHILD_PROCESS_RESTRICTED`: no child processes. Raises `JOB_OBJECT_MSG_ACTIVE_PROCESS_LIMIT` on the completion port → **alert in the report** (in practice, with the child-process policy active, creation is rejected before reaching the Job; see §2.7). |
| No breakaway | do not set `JOB_OBJECT_LIMIT_BREAKAWAY_OK` | Children cannot escape the Job. |
| Memory | `JOB_OBJECT_LIMIT_JOB_MEMORY` | Committed-memory ceiling = `Xmx` + headroom for native heap, metaspace, GPU driver and natives (initial proposal: `Xmx × 1.5 + 2 GiB`, **[to be validated with a prototype]**: drivers commit a lot of memory and a tight limit turns into a hard-to-diagnose crash). Raises `JOB_OBJECT_MSG_JOB_MEMORY_LIMIT`. |
| Unhandled exception | `JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION` | Avoids a hanging WER dialog. |
| CPU (optional) | `JobObjectCpuRateControlInformation` | "Background" mode / limit mining. |
| UI restrictions | `JOBOBJECT_BASIC_UI_RESTRICTIONS` | See below. |
| Events | `JobObjectAssociateCompletionPortInformation` | `JOB_OBJECT_MSG_NEW_PROCESS`, `..._EXIT_PROCESS`, `..._ABNORMAL_EXIT_PROCESS`, limits → feed the sandbox report. |

UI restrictions (`JOB_OBJECT_UILIMIT_*`) and their impact on Minecraft:

| Flag | Effect | Recommendation |
|---|---|---|
| `HANDLES` | Prevents using USER handles (windows, hooks) of processes outside the Job | **Only with the clipboard limits** (Strict, or clipboard Deny). **Measured:** it also makes `GetClipboardData` fail with `ERROR_INVALID_HANDLE` (the data handle belongs to the process that copied), so pasting into the game broke in Balanced. Without it, UIPI still blocks the Low-IL container from messaging or hooking higher-IL windows. Test: `hermes-sandbox/tests/clipboard.rs`. |
| `GLOBALATOMS` | Isolated atom table | On. |
| `DESKTOP` | Prevents creating/switching desktops | On. |
| `EXITWINDOWS` | Prevents logoff/shutdown | On. |
| `SYSTEMPARAMETERS` | Prevents `SystemParametersInfo` writes | On. **[to be validated]**: some LWJGL version changes parameters (e.g. sticky keys) in fullscreen. |
| `DISPLAYSETTINGS` | Prevents `ChangeDisplaySettings` | **Careful:** LWJGL 2 exclusive fullscreen (MC ≤ 1.12) and the LWJGL 3/GLFW video mode switch resolutions. On only in the Strict profile, or when the fullscreen resolution equals the native one. |
| `READCLIPBOARD` / `WRITECLIPBOARD` | Blocks clipboard reads/writes | Configurable per instance (see §5.2.1). |

**Mouse capture is not a UI limit (measured, fixed).** With the sandbox on, the captured cursor
escaped the game window. GLFW (LWJGL 3) confines the hidden cursor with `ClipCursor` and
re-centres it with `SetCursorPos`, LWJGL 2 does the same; both require `WINSTA_WRITEATTRIBUTES`
on the window station, which `WinSta0` grants only to the logon SID. Inside the AppContainer both
returned `ERROR_ACCESS_DENIED`, even with the window in the foreground; none of the flags above
changes that (each measured alone in a plain Job). `spawn` therefore adds one ACE for the
container SID with exactly `WINSTA_WRITEATTRIBUTES` before `CreateProcessW` (access to the window
station is evaluated when the process connects to it) and removes the container's ACEs when the
process handle is dropped. What else that right allows stays closed by `SYSTEMPARAMETERS`,
`DISPLAYSETTINGS` (Strict) and the clipboard limits. `SetCursorPos` from the Low-IL process is
also refused while a higher-IL window has the focus (UIPI); the game only re-centres the cursor
while its own window is focused. Test: `hermes-sandbox/tests/cursor_clip.rs` (ignored,
interactive desktop). Alternative kept in reserve: a launcher-side broker that clips the cursor to
the game's client area while its window is foreground and the cursor is hidden.

#### 2.1.5 ACLs for the instance and shared resources

Proposed on-disk layout (Hermes root under `%LOCALAPPDATA%\Hermes`, never under `Documents`, to avoid interaction with Defender's Controlled Folder Access and OneDrive). With the virtual-drive decision (§2.8), this data root is also exposed through a drive letter during game sessions:

```
%LOCALAPPDATA%\Hermes\
  data\                 ← launcher ONLY (accounts, cache, database). No ACE for the sandbox.
  java\<runtime>\       ← RX for capability "hermesSharedRuntime" (managed runtimes, see 04 §2.4)
  libraries\            ← RX for capability "hermesSharedLibs"
  assets\               ← RX for capability "hermesSharedLibs"
    skins\              ← RW: skin/cape cache the game downloads into (shared by all instances)
  instances\<id>\
    .hermes\            ← launcher ONLY (integrity manifest, policy)
    natives\            ← RX for the instance SID (extracted by the launcher)
      runtime\          ← RW: jna.tmpdir / LWJGL / Netty run-time extraction (loads in Balanced only)
    mods\               ← RX for the instance SID (RW only if the user allows it)
    minecraft\          ← RW for the instance SID (config, saves, logs, screenshots…)
    home\ tmp\          ← RW for the instance SID (user.home, java.io.tmpdir)
```

- Granting via `SetEntriesInAclW` + `SetNamedSecurityInfoW` with `EXPLICIT_ACCESS_W` (`TRUSTEE_IS_SID`, `SUB_CONTAINERS_AND_OBJECTS_INHERIT` inheritance).
- **`assets\skins` is the one writable shared folder.** Minecraft saves every downloaded skin and cape to `<assetsDir>/skins/<xx>/<hash>` and does not load a texture it cannot save. The launcher creates the folder before the grant (removing any link found in its place). *Accepted risk:* the game does not revalidate cached files, so a malicious mod in one instance can replace a skin or cape that other instances then show, and hand them a crafted image to decode. A per-instance cache would need a path redirection that also covers `java.io` (the NIO shim does not).
- **Shared resources get an ACE for a custom capability SID**, derived with `DeriveCapabilitySidsFromName`, not for each instance SID: we apply the ACL **once** (without rewriting the `libraries/` tree for every instance) and revoke centrally. The precedent is Chromium's `lpacChromeInstallFiles`. **[to be validated with a prototype]**: that custom capabilities work outside MSIX packages when passed in `SECURITY_CAPABILITIES`. Chromium does this with an unpackaged executable, so the expectation is positive. *F1 status:* the prototype grants per-instance-SID ACEs (see §2.7); custom capabilities are still TODO.
- For LPAC, the Java runtime folder and the DLLs it loads also need RX via a capability, because `ALL APPLICATION PACKAGES` does not apply.
- **Known traversal problem:** the AppContainer token has `SeChangeNotifyPrivilege` (*bypass traverse checking*), so opening `C:\Users\u\AppData\Local\Hermes\instances\x\minecraft\options.txt` works without ACEs on the ancestors. But **listing** or **canonicalizing** ancestors fails. *Measured by the prototype (§2.7):* `Path.toRealPath()` fails with `AccessDeniedException` on every JDK tested, and JDK 24+ cannot even initialize `java.security`. This is what motivated the virtual-drive decision (§2.8).
- ACLs are applied when the instance is created and verified (not rewritten) on each launch; **repair** only on divergence (applying ACLs to large trees is slow, a problem Codex also reported). The implementation is idempotent: it reads the DACL first and writes nothing if an allow ACE for the SID (or `ALL APPLICATION PACKAGES`, outside LPAC) already covers the access.
- On instance deletion: `DeleteAppContainerProfile` + removal of the ACEs (or of the folder). The implementation records every ACL change in a JSON **ledger** so they can be revoked exactly (`revoke_ledger`).

#### 2.1.6 Process mitigations

| Mitigation | Use? | Reason |
|---|---|---|
| DEP, high-entropy/forced ASLR, SEHOP | Yes | No cost for the JVM. (DEP/SEHOP are implicit on x64.) |
| *Strict handle checks* | **No — explicitly ALWAYS_OFF** (decided 2026-12) | Measured: with the policy on, Minecraft 1.12.2 (LWJGL 2) died with `STATUS_INVALID_HANDLE` (0xC0000008, no `hs_err`) during `Display.create` in 4/12 Balanced and 5/12 Off launches (the same code was reported for a Fabric 1.21.1 pack with Controlify/SDL; a minimal Controlify instance did not reproduce it); GPU drivers and native window/audio/input libraries touch stale handles on some paths, which the policy turns into a non-continuable exception. Without it: 0 failures (see `crates/hermes-launch/docs/lwjgl2-startup-crashes.md`). It is set to ALWAYS_OFF rather than omitted so no container default can enable it. It only hardens handle-reuse exploits; the AppContainer boundary is unaffected. |
| *Image load*: no remote images | Yes (every profile) | Prevents loading a DLL from a network share. |
| *Image load*: no Low-labeled images (`IMAGE_LOAD_NO_LOW_LABEL`) | **Strict only** (decided, §2.9) | Every file the AppContainer process writes carries the Low label, so this refuses any DLL the game or a mod extracted itself. Balanced turns it off so mods that extract natives at runtime (voice chat codecs, sqlite-jdbc, Discord RPC) work; the process stays in the AppContainer either way. In both profiles the launcher extracts natives into an RO folder and points `org.lwjgl.librarypath`/`java.library.path`/`jna.boot.library.path` at it. `hermes_sandbox::SpawnOptions::block_low_label_images` overrides the profile default. |
| *Extension point disable* (AppInit DLLs, legacy hooks) | Yes, with testing | **[to be validated]**: legacy CJK IMEs. |
| ACG (*dynamic code prohibited*) | **No** | The JVM's JIT generates code. |
| CIG (only Microsoft-signed binaries) | **No** | `jvm.dll`, LWJGL and third-party GPU ICDs. |
| *Font disable* (fonts outside `%windir%\Fonts`) | Evaluate | Java2D uses its own rasterizer; modern MC rasterizes fonts via STB/FreeType from files inside the jars. Probably harmless. **[to be validated]** (not enabled in F1). |
| *Win32k lockdown* | **No** | The game needs a window, input and GDI/User32. |

### 2.2 Known practical problems: JVM, GPU and audio inside an AppContainer

The table gathers what is documented or observed in similar projects and what we anticipate. Anything without a direct source is marked; items measured by the F1 prototype point to §2.7.

| Area | Problem | Proposed mitigation |
|---|---|---|
| **`%TEMP%`** | AppContainer processes have no access to the user's `%TEMP%`; in fact Windows **rewrites** `TEMP`/`TMP` (and `LOCALAPPDATA`) for the container to `<LOCALAPPDATA>\Packages\<name>\AC[\Temp]` (measured, §2.7). The JVM creates `hsperfdata_<user>` in the temp directory. LWJGL 3 extracts natives to `java.io.tmpdir/lwjgl<user>/`; JNA to `jna.tmpdir`; many mods use `File.createTempFile`. | Always pass `-Djava.io.tmpdir=<instance>\tmp` explicitly (environment variables are overridden); `-XX:-UsePerfData` (disables `jps`/`jcmd`, acceptable; enable in diagnostic mode); `-Dorg.lwjgl.system.SharedLibraryExtractDirectory`/`librarypath` for pre-extracted natives. |
| **`user.home` and `%APPDATA%`** | The JDK resolves `user.home` from the user profile (inaccessible). Mods write to `~/.minecraft`, `~/.fabric`, global caches, `.mixin.out`. Old MC uses `%APPDATA%\.minecraft` if `--gameDir` is not passed. | `-Duser.home=<instance>\home`; `APPDATA`, `LOCALAPPDATA`, `USERPROFILE` and `HOMEPATH` pointing inside the instance; always `--gameDir`. `LOCALAPPDATA` **must** be present in the environment block, otherwise `CreateProcessW` fails (§2.7). |
| **Registry** | AppContainer can read much of `HKLM` (granted to `ALL APPLICATION PACKAGES`) but not write; `HKCU` is very limited. Java's Preferences API writes to `HKCU\Software\JavaSoft\Prefs`: the well-known "Could not open/create prefs root node" warning is expected (harmless). In LPAC, reading `HKLM` requires `registryRead`. | Accept the warning; in LPAC, include `registryRead`. **[to be validated]**: keys that NVIDIA/AMD/Intel ICDs read in `HKCU`. |
| **OpenGL driver (ICD)** | `opengl32.dll` discovers the vendor ICD (e.g. `nvoglv64.dll`, `atio6axx.dll`, `ig*icd64.dll`) by querying the adapter via D3DKMT/registry, and loads it from the **DriverStore** (`System32\DriverStore\FileRepository\...`). UWP apps use D3D, **not OpenGL** (UWP never officially supported OpenGL). Hence OpenGL ICDs inside an AppContainer are a **path vendors rarely exercise**. | Mandatory spike on NVIDIA/AMD/Intel (§9). If it fails in AppContainer: fall back to a restricted token (§2.4). Still untested in F1 (no LWJGL test yet). |
| **Driver shader caches** | Drivers write caches to `%LOCALAPPDATA%\NVIDIA\GLCache`, `...\AMD\GLCache`, `%USERPROFILE%\AppData\LocalLow\...`. Without access there is no cache → *stutter*. Possible hard failure in drivers that do not handle the error. | **[to be validated]**: some drivers honor environment variables for the cache path (NVIDIA documents `__GL_SHADER_DISK_CACHE_PATH` on Linux; we found no documented equivalent on Windows). Alternative: pre-create the driver cache folders with an ACE for the shared capability (acceptable: shader cache is not sensitive data, but it is a channel **between instances**; evaluate). |
| **Vulkan** (MC 26.2+ will use Vulkan by default when supported; OpenGL will be removed after the testing period) | The Vulkan Loader reads `HKLM\SOFTWARE\Khronos\Vulkan\{ExplicitLayers,ImplicitLayers,Drivers}` and JSON manifests of drivers and implicit layers (Steam overlay, OBS, RTSS, NVIDIA/AMD) in `Program Files`. In LPAC none of this is readable without a grant. | **[to be validated with a prototype]**: as soon as there is a stable Vulkan snapshot. Implicit overlay layers **should** fail (it is desirable that they not inject into the game), but the loader must keep working. Provide `VK_LOADER_LAYERS_DISABLE` for diagnostics. |
| **Overlays and capture** | Discord overlay, Steam overlay, RTSS/Afterburner and OBS game capture inject DLLs. In an AppContainer, injection may fail due to the overlay DLLs' ACLs. OBS has explicit support for UWP games (it adjusts the hook DLL's ACLs). | Document: OBS "window/display capture" keeps working; "game capture" **[to be validated]**. Blocking third-party overlays is, from a security standpoint, desirable. |
| **Fonts** | `C:\Windows\Fonts` is readable by `ALL APPLICATION PACKAGES`. In LPAC, **[to be validated]**. Relevant for old versions (AWT) and mods with Swing UI (installers, Forge error screens). | Test 1.2.5–1.6 (AWT/applet) and Forge error screens. |
| **Audio** | UWP apps use WASAPI normally (`AudioSrv` brokers it). LWJGL 3 ships OpenAL Soft with a WASAPI backend. LWJGL 2 (MC ≤ 1.12) ships an old OpenAL Soft with DirectSound/WinMM, which on Vista+ are emulated on top of the same pipeline. **Measured:** sound starts inside the AppContainer on 1.12.2 (no capability needed). LWJGL 2 has a latent bug that is *not* sandbox-specific: `AL.create()` hands `alcCreateContext` a pointer past the end of its (unflipped) attribute buffer, so OpenAL Soft parses uninitialised heap memory and can crash in `OpenAL64.dll` (`EXCEPTION_ACCESS_VIOLATION`). | `hermes-launch` adds `-Dsun.nio.PageAlignDirectMemory=true` for LWJGL 2 classpaths, which guarantees zeroed memory after every direct buffer (details: `crates/hermes-launch/docs/lwjgl2-startup-crashes.md`). Still **[to be validated]**: default device switching (MMDevice notifications). |
| **Microphone** (voice mods: Simple Voice Chat, Plasmo Voice) | In packaged apps this is the `microphone` *device capability*, subject to Windows privacy settings. **Measured (Windows 11 26200, `hermes-sandbox/tests/microphone_wasapi.rs`):** for our *unpackaged* AppContainer the capability is **not enforced**: WASAPI capture (and Java's `TargetDataLine`) opens and delivers packets with or without it, exactly as unsandboxed. The only gate is the global privacy switch "Let desktop apps access your microphone" (with it off, unsandboxed, allowed and denied runs all fail at `GetDefaultAudioEndpoint` with `0x80070490`). | Per-instance override (`SandboxSettings.overrides.microphone`), independent of the profile. `Allow` adds the `microphone` capability (SID from `DeriveCapabilitySidsFromName`; verified in the token through `TokenCapabilities`), so the policy is right once Windows enforces it; `Deny` and `Ask` grant nothing. "Ask" is not offered in the UI: the capability is fixed at process creation and no broker could grant it later. The UI states that "Blocked" cannot stop the microphone on Windows yet. Real enforcement needs LPAC or an audio broker **[open]**. Strict additionally refuses natives that mods extract (`IMAGE_LOAD_NO_LOW_LABEL`), which some voice mods need. |
| **Named pipes** | A pipe created by another process is only accessible if its DACL grants the AppContainer SID (and the integrity label allows it). E.g. Discord IPC (`\\.\pipe\discord-ipc-0`) will **not** be accessible, and Rich Presence mods stop working. | Desirable from a security standpoint. Offer a **filtered Rich Presence proxy** in the broker (only `SET_ACTIVITY`) in a later phase. |
| **Loopback** | Blocked for AppContainer unless the instance's "Servers on this PC" permission exempts the container (§5.3.2; outbound only). Integrated singleplayer uses an in-memory channel (Netty `LocalChannel` since 1.7; `MemoryConnection` in 1.3–1.6) and **should not** depend on loopback. **[to be validated]** on 1.2.5 (no integrated server) and on mods that open local HTTP servers (web maps such as BlueMap/Dynmap on the client, debug). "Open to LAN" requires `privateNetworkClientServer` plus the firewall prompt. | Document breakages; LAN as a toggle. |
| **Narrator / TTS** (`com.mojang:text2speech`) | Uses SAPI/COM and screen readers. COM activation from an AppContainer requires the COM server to allow apps. **[to be validated]** | Accessibility: if it breaks, offer an explicit, documented exception. |
| **JIT, CDS, page sizes** | The JIT needs executable memory (do not use ACG). The default CDS archive (`classes.jsa`) is read from the runtime (RO, OK). `-XX:+UseLargePages` requires `SeLockMemoryPrivilege`, absent in the sandbox. | Remove `UseLargePages` from default arguments in the sandbox; warn if the user adds it. |
| **Crash reports and `hs_err_pid*.log`** | Written to `user.dir`/tmp. | Already inside the instance. `-XX:ErrorFile=<instance>\logs\hs_err_%p.log`. |
| **Path canonicalization (`toRealPath`)** | The JDK's Windows `toRealPath` (`WindowsLinkSupport.getRealPath`) calls `FindFirstFile` on every path component, which needs *list* rights on every ancestor. An AppContainer cannot list `C:\` nor `C:\Users\<user>` on a default install. **Measured (§2.7):** fails on every JDK; JDK 24+ cannot load `java.security`. | Virtual drive for the data root (§2.8). |
| **Exclusive fullscreen** | `ChangeDisplaySettings` (see Job UI limits). | See §2.1.4. |
| **DPI / scaling** | DPI manifest of `javaw.exe` versus the child process; unrelated to the sandbox. | N/A. |
| **Drives without ACLs** (FAT32/exFAT, USB sticks) and **network shares** | Volumes without ACLs have no DACL to check. **[to be validated with a prototype]**: whether an AppContainer can read `E:\` on exFAT. If it can, it is a **real leak**. | Mandatory canary test; if it leaks, document it as a residual risk or block it via a minifilter (out of initial scope). |
| **Screen capture via GDI** | **[to be validated]**: whether a Low/AppContainer process can `BitBlt` the whole screen (`GetDC(NULL)`). The modern Graphics Capture API requires the `graphicsCapture` capability, but GDI is legacy. | Canary test; documented residual risk. |
| **Keylogging** | UIPI blocks hooks and messages to higher-IL windows. `GetAsyncKeyState` and Raw Input with `RIDEV_INPUTSINK` from Low IL/AppContainer: **[to be validated with a prototype]**. There are indications that Windows filters keyboard state for background AppContainers, but we found no official documentation. | Mandatory canary test; `JOB_OBJECT_UILIMIT_HANDLES`. |

### 2.3 How other projects solve it

- **Chromium:** broker/target architecture. The browser process (broker) is not sandboxed; targets run with a restricted token + Job + alternate desktop (renderers do not create windows!) + mitigations + (for some services) AppContainer/LPAC with `lpac*` capabilities. API interception (`sandbox/win/src/*_interception`) redirects denied calls to the broker, which applies policy. GPU: restricted token, Low IL, Job; AppContainer for the GPU exists as a feature disabled by default. **What to copy:** a broker with explicit policy, custom capabilities for shared folders, a diagnostics page (`chrome://sandbox`). **What cannot be copied:** the alternate desktop (the game needs a visible window on the interactive desktop) and interception (large C++ code tightly coupled to Chromium).
- **Firefox:** reuses Chromium's sandbox code on Windows. Content processes use a restricted token + Low IL + Job + *win32k lockdown* (possible because content does not draw windows). The GPU process has a weaker sandbox, also for driver compatibility.
- **Windows Sandbox:** a lightweight VM (Hyper-V, separate kernel, dynamic image of the host) with optional vGPU (WDDM GPU paravirtualization), otherwise WARP (software). Excellent isolation, but: a disposable instance every session, only Pro/Enterprise/Education (not on Home), no window integration (it is a whole desktop inside a window), the vendor's OpenGL inside the guest is **not** guaranteed (vGPU exposes D3D; the host's OpenGL ICD is not projected into the guest — **[to be validated]**), and **fractureiser already detected** the `WDAGUtilityAccount` user to change its behavior.
- **Win32 App Isolation (Microsoft, preview since 2023):** AppContainer for Win32 apps packaged as MSIX, with `isolatedWin32-*` capabilities and a file-access broker that prompts the user. Validates the "Win32 + AppContainer + file broker" concept, but requires MSIX packaging of the **isolated process** (`javaw.exe` + mods, which we do not control) and was still in preview in 24H2. A design reference, not a dependency.
- **Codex (OpenAI, 2025):** evaluated AppContainer and discarded it for its case (open-ended workloads such as shells, git and compilers), choosing dedicated local users + restricted tokens + per-user firewall rules, created by an elevated setup binary. Lesson for us: **network isolation without AppContainer requires elevation at some point**, and touching ACLs on large trees is slow.

### 2.4 Alternatives and components evaluated

| Option | Isolation | MC/GPU compatibility | Integration cost | License / distribution | Verdict |
|---|---|---|---|---|---|
| **AppContainer (unpackaged Win32)** | High (files, registry, network, objects) | Medium–high expected; OpenGL ICD **[to be validated]**; JVM measured OK for Java 8–23, JDK 24+ needs §2.8 | Medium | Native | **Primary layer** (Balanced profile). Implemented in F1. |
| **LPAC** | Very high | Low–medium (drivers) | High (capability list per driver) | Native | **Experimental Strict profile**, with automatic detection. Opt-in in F1 (`experimental_lpac`). |
| **Restricted token + Low IL + Job** | Medium (reads protected if restricting SIDs are right; no native network control) | High (normal desktop path) | Medium | Native | **Fallback** when AppContainer breaks the GPU. Not implemented yet. |
| **Dedicated local user** (Codex model) | High for files (the real user's profile is inaccessible); network via per-user firewall rule | High, but requires granting the sandbox user access to the interactive *window station*/desktop, and audio runs in another user's session **[to be validated]** | High (elevated setup, credentials via DPAPI, ACLs) | Native | Alternative to study if AppContainer fails broadly. Not the first choice. |
| **Job Object** | Resource containment, not access control | Full | Low | Native | **Always on.** Implemented in F1. |
| **Windows Sandbox** | Very high (VM) | Low (uncertain GPU/OpenGL, no window integration, single session, not on Home) | High (`.wsb` file, mapped folders, IPC bridge) | Windows component | **Not** for playing. Possible future "Lab: open a suspicious mod in a disposable VM". |
| **Hyper-V + GPU-P** | Very high | Low (GPU partitioning is not officially supported on clients, manual setup) | Very high | Native (Pro) | Discarded. |
| **Sandboxie-Plus** | High (kernel driver with FS/registry redirection) | Good with games in general | **Not embeddable**: the core is GPLv3 and the driver needs a kernel signature only the maintainer has | GPLv3 (incompatible with embedding into a non-GPL binary); advanced features require a supporter certificate | **Do not embed.** Optional: detect an installation and offer "launch via Sandboxie" by calling `Start.exe /box:` as an **external program** (aggregation, not linking; validate with legal). |
| **`windows` crate** (Microsoft) | — | — | Official, complete and maintained bindings (AppContainer, Job, Security, WFP `Fwpm*`) | MIT/Apache-2.0 | **Implementation base.** Used by `hermes-sandbox`. |
| **`rappct` crate** | — | — | High-level abstraction for AppContainer/LPAC: profiles, capabilities, launch, ACLs, token introspection, network isolation helpers (`net` feature, which **changes global firewall state**), diagnostics. Version 0.13.x (2025–2026), Rust ≥ 1.90 | Check the license in `Cargo.toml` | **Promising but immature** (0.x, few maintainers, no audit history). Used only as a **reference**; `hermes-sandbox` does not depend on it. |
| **Chromium sandbox code** (`sandbox/win`) | — | — | Large C++, coupled to Chromium's `base/`; costly FFI | BSD-3 | **Design reference** (policies, capability list, mitigations). Do not integrate. |
| **`gaol` crate** (Servo) | — | — | No relevant Windows implementation; not actively maintained | MPL-2.0 | Discarded. |
| **`birdcage`** (Phylum), **`landlock`**, **`seccompiler`**/**`libseccomp`**, **`extrasafe`** | — | Linux/macOS | See §3/§4 | Various (check `birdcage`'s license) | Relevant for Linux/macOS. |

### 2.5 Recommended Windows architecture: layers with fallback

```
                ┌──────────────────────────────────────────────────────────┐
 Hermes (Medium IL, user)                                                  │
   ├─ Broker (internal thread/service) ─ named pipe, DACL for instance SID │
   ├─ Scanner + integrity verifier (before launch)                         │
   └─ Instance launcher                                                    │
        │  creates Job (kill-on-close, 1 process, memory, UI limits)       │
        │  picks LEVEL (below) and calls CreateProcess* with attributes    │
        ▼                                                                  │
 ┌────────────── javaw.exe (instance X) ──────────────────────────────┐    │
 │ N3 LPAC + minimal caps + custom caps (runtime/libs)      [Strict]   │    │
 │ N2 AppContainer + network caps per policy                [Balanced] │    │
 │ N1 Restricted token + restricting SIDs + Low IL     [Compatibility] │    │
 │ N0 No access isolation (Job + scanner only)     [Off, with warning] │    │
 └─────────────────────────────────────────────────────────────────────┘   │
   Network: N2/N3 → capabilities + (optional) WFP filters by package SID   │
            N1/N0 → "allow all" only (or WFP filter by exe path/user, with elevated helper)
                └──────────────────────────────────────────────────────────┘
```

Rules:

1. **Job Object at every level**, including N0.
2. **One identity per instance:** one AppContainer profile per instance, which guarantees O-5. The implemented name is `HermesClient.<instance-id>` (truncated + FNV-1a hash if longer than 64 characters; earlier drafts of this document used `Hermes.Instance.<uuid>`). Shared resources via custom capabilities.
3. **Level selection:** the user picks the *profile* (Strict/Balanced/Off). Strict tries N3; Balanced tries N2. **Fallback is never silent:** if the chosen level fails the probe (§2.6) or `check_startup` (the process dies early), Hermes shows what failed and offers the next lower level **for this instance and this driver**, remembering the decision (key: `instance + GPU + driver version + runtime version`). A driver update reopens the probe.
4. **Natives and runtime out of write reach:** extracted by the launcher, RO for the game.
5. **`mods/` RO by default:** prevents the fractureiser pattern of reinfection inside the instance. Toggle "Allow the game to modify the mods folder" with a warning, needed by some auto-updaters.
6. **Integrity manifest** (`.hermes/manifest`): hash of every jar/dll/script in `mods/`, script `config/` (`kubejs/`, `scripts/`) and natives; verified before every launch; unexpected difference → alert and quarantine (§6).
7. **Data root on a virtual drive** during sessions (§2.8), so the JVM can canonicalize its own paths.

Illustrative launch sequence (pseudocode; the real implementation is `hermes_sandbox::Sandbox::spawn`, summarized in §2.7):

```rust
// Illustrative. Real Win32 API names; error handling omitted.
let sid = derive_or_create_appcontainer_profile(&appcontainer_name(&id))?; // CreateAppContainerProfile / DeriveAppContainerSidFromAppContainerName
let caps = capabilities_for(policy, opts) // internetClient? privateNetworkClientServer? microphone? (implemented)
    .chain(derive_capability_sids(["hermesSharedRuntime", "hermesSharedLibs"]));      // DeriveCapabilitySidsFromName
ensure_acls(&instance_dir, &sid)?;                    // SetEntriesInAclW + SetNamedSecurityInfoW (only if divergent)
let job = create_job(JobLimits { kill_on_close: true, active_processes: 1,
                                 job_memory: mem_budget, ui: ui_limits(policy) })?;
let attrs = ProcThreadAttrs::new()
    .security_capabilities(&sid, &caps)               // PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES
    .lpac(policy.strict)                              // ..._ALL_APPLICATION_PACKAGES_POLICY
    .child_process_restricted()                       // ..._CHILD_PROCESS_POLICY
    .job_list(&[job])                                 // ..._JOB_LIST
    .mitigations(MITIGATIONS)                         // ..._MITIGATION_POLICY
    .handle_list(&[stdout_w, stderr_w]);              // ..._HANDLE_LIST
spawn(java_exe, sanitized_args, sandbox_env(&instance_dir), attrs)?; // CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS
```

### 2.6 Diagnostic mode and probes

**Compatibility probe** (before the first launch of an instance at a new level, and after a driver or runtime change). Each step runs at the **same sandbox level** as the game:

1. `java -version` (does the JVM start? JIT OK?).
2. Our own minimal probe program (a Hermes-signed jar) that: creates an invisible GLFW window, an OpenGL context (max version and 3.2 core), reads `GL_RENDERER`/`GL_VERSION`, creates a Vulkan context if applicable, opens an OpenAL device, writes and reads in `tmp/` and `minecraft/`, calls `toRealPath()` on the instance folder, initializes `SecureRandom`/TLS, and **tries** forbidden actions (read `%USERPROFILE%\Documents`, write to `HKCU\...\Run`, create a process, connect to `1.1.1.1:443` when the network should be blocked, read the clipboard when blocked). The forbidden attempts **must fail**: it is a self-test of the sandbox, not just of compatibility. (The F1 integration tests already run a Java probe covering files, temp files, processes and network; see §2.7.)
3. Result: `OK` / `GPU failed` / `audio failed` / `sandbox leaking` (the last one blocks the launch and produces a bug report).

**Diagnostic mode** (per-instance toggle, labeled "for support"):

- Enables `-XX:+UsePerfData`, verbose LWJGL logs (`-Dorg.lwjgl.util.Debug=true`, `-Dorg.lwjgl.util.DebugLoader=true`), relevant `-Xlog`, `VK_LOADER_DEBUG=error,warn` when on Vulkan.
- Captures stdout/stderr, Job events (processes and limits), exit codes and `hs_err`.
- Scans the log for `AccessDeniedException`, `java.nio.file.AccessDeniedException`, `UnsatisfiedLinkError`, `GLFW error 65542/65543`, `Pixel format not accelerated`, `Error loading java.security file` and correlates them with paths.
- **Honest limitation on Windows:** there is no user-mode API, without elevation, that returns "list of accesses denied to process X". Options: (a) log heuristics (default); (b) optional, with elevation: an ETW object-audit/WFP session (`FwpmNetEventSubscribe0` for network drops requires admin privileges and enabled auditing); (c) tell the user to use Process Monitor with a pre-built filter (we export the `.PMF` filter).
- Produces a **diagnostic bundle** (zip) without sensitive data: effective policy, effective ACLs of the instance (SDDL), OS/driver/GPU versions, redacted log (tokens removed).

### 2.7 F1 prototype results (Windows 11)

`crates/hermes-sandbox` implements F1 directly on the official `windows` crate (no `rappct`, no code copied from GPL projects; the Chromium sandbox was only a conceptual reference). The full API and findings are in `crates/hermes-sandbox/README.md`; this section summarizes what was measured.

**What `Sandbox::spawn` does:**

1. Validates the plan (absolute paths, no NULs, environment names, case-insensitive duplicates, 32,767-character command-line limit; also rejects plans without `LOCALAPPDATA`, see below). Arguments are only exposed when building the command line; logs use the masked command (`LaunchPlan::display_command()`).
2. **Job Object, always** (also for Off): `KILL_ON_JOB_CLOSE`, `DIE_ON_UNHANDLED_EXCEPTION`; `ACTIVE_PROCESS = 1` when child processes are not allowed; `JOB_MEMORY` when a memory limit is set; completion port → `SandboxEvent` thread. UI restrictions (not in Off): `GLOBALATOMS`, `DESKTOP`, `EXITWINDOWS`, `SYSTEMPARAMETERS`; Strict adds `DISPLAYSETTINGS`; `HANDLES` plus clipboard read/write blocked in Strict or when the instance's clipboard policy is Deny (`HANDLES` alone already breaks pasting).
3. **AppContainer** (Balanced/Strict): profile `HermesClient.<instance-id>`, created or derived. Capabilities: `internetClient` for "Allow all", plus `privateNetworkClientServer` only with LAN enabled; none for "Block". LPAC only with the `experimental_lpac` option.
4. **ACLs** for the container SID: read/write on the plan's writable paths, read/execute on read-only paths, on the Java home and on the working directory if not covered, plus the host paths of extra mounts. Idempotent (no write if an existing ACE already covers the access; `C:\Program Files\Java` is never touched). Every change goes into `SpawnReport::acl_grants` and a JSON **ledger**; `revoke_ledger` removes exactly those ACEs.
5. `CreateProcessW` with `STARTUPINFOEXW`: `HANDLE_LIST` (only NUL stdin + stdout/stderr pipes are inherited), `JOB_LIST` (in the Job from creation, no race), `CHILD_PROCESS_POLICY = RESTRICTED` when children are not allowed, `MITIGATION_POLICY`, `SECURITY_CAPABILITIES`, and `ALL_APPLICATION_PACKAGES_POLICY` for LPAC. Flags `CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS`; the environment block is built **only** from the launch plan.
6. "Server list only" network policy returns `Unsupported` (fails closed) until F4 (WFP).

Mitigations applied: force-relocate images, heap-terminate, bottom-up ASLR, high-entropy ASLR, extension-point disable, no remote images, no Low-label images (Strict only). Strict handle checks were applied in F1 and later set to ALWAYS_OFF (§2.1.6). Not used: ACG, CIG, win32k lockdown, font-disable.

**Measured results** (Windows 11 Pro 10.0.26200, x64, RTX 5070 Ti; 9 unit + 13 integration tests pass, 2 ignored):

| Check | Result |
|---|---|
| `cmd /c echo` in AppContainer (network blocked) | Runs, exit 0, output captured via async pipes |
| Environment | Only the plan's variables. Windows **rewrites** `LOCALAPPDATA`, `TEMP`, `TMP` to `<LOCALAPPDATA>\Packages\<name>\AC[\Temp]` |
| Read a file in another, non-granted folder | `Access is denied`; the control run with Off reads it |
| Write inside a read/write grant | Works **without** the Low integrity label (an AppContainer writes into Medium-labeled folders when the DACL grants its SID) |
| Child process (`cmd /c cmd /c echo`) | **Blocked** ("The system cannot execute the specified program") |
| Same with Off + child processes disallowed | Blocked as well (the child-process policy acts before the Job limit) |
| `kill()` on a running process | Whole Job terminated in < 5 s |
| Early exit within `check_startup` | Typed error `AppContainerFailed { stage: EarlyExit, code }`, so the UI can offer a fallback explicitly |
| Low label opt-in + ledger + `revoke_ledger` | Works; after revocation, writing with a read-only grant fails |
| `java -version` in AppContainer with all mitigations | **OK for all 9 installed runtimes**: Oracle JDK 8u202, JRE 8u202, JRE 8u431, JDK 11, 17, 21, 23, 25, Microsoft OpenJDK 11 |
| Java probe (JDK 11/17/21/23): read a secret, write to the instance, `createTempFile`, `ProcessBuilder`, socket to 1.1.1.1:443 | Read **denied**, write **OK**, temp file **OK** (with explicit `-Djava.io.tmpdir`), process **denied**, network **fails** when blocked and **connects** with Allow all |
| `Path.toRealPath()` on the instance folder (every JDK) | **Fails** with `AccessDeniedException` |
| JDK 25 probe | **Fails**: `InternalError: Error loading java.security file` |
| JDK 25 from a **copy** under a `subst` drive whose root the container may list | **Works** (temp file, `SecureRandom`, everything above) |

Not tested yet: OpenGL/GLFW window, LWJGL, audio, Minecraft itself, LPAC, exFAT/GDI/keyboard canaries.

**Findings that shaped the code:**

- **Java 8–23 OK, JDK 24+ broken by `toRealPath`.** The JDK's Windows `toRealPath` calls `FindFirstFile` on every component and needs *list* rights on every ancestor (`C:\`, `C:\Users\<user>`), which an AppContainer does not have. Any `toRealPath` on the instance folder fails (Fabric Loader and many mods call it), and JDK 24+ cannot even initialize `java.security` (it loads `conf/security/java.security` through `toRealPath`), so TLS, `SecureRandom` and `createTempFile` break. Fix: §2.8.
- **`DETACHED_PROCESS` fix.** With `CREATE_NO_WINDOW`, console programs (`java.exe`, `cmd.exe`) died with `STATUS_DLL_INIT_FAILED` (0xC0000142): the console host (`conhost.exe`) counts as a second process in the Job (`ActiveProcessLimit = 1`). `DETACHED_PROCESS` (no console at all) fixes it.
- **`LOCALAPPDATA` is mandatory.** `CreateProcessW` with `SECURITY_CAPABILITIES` fails with `ERROR_ENVVAR_NOT_FOUND` if `LOCALAPPDATA` is missing from the environment. `spawn` rejects such plans; `hermes-launch` must set `LOCALAPPDATA` (inside the instance) and pass `-Djava.io.tmpdir` explicitly, because Windows overrides `TEMP`/`TMP`.
- **No Low label by default.** The Low integrity label is unnecessary for writes, so it is off by default (it would also let any Low-IL process of the user write there, and it would block loading natives from those folders under the no-Low-label image mitigation).
- **Child-process event.** With the child-process policy active, `ChildProcessBlocked` (Job `ACTIVE_PROCESS_LIMIT`) is not emitted: creation is rejected before it reaches the Job. The Job limit is a second layer; the report must not rely on that event alone.

**Open issues from F1:** restricted token + Low IL fallback (N1) not implemented; GPU/OpenGL inside the AppContainer unvalidated; `HANDLES` restriction vs. IMEs/overlays unvalidated; extra mounts grant only the host path (projection into the game dir is TODO); first ACL grant on a large `libraries/` tree is slow (custom capability SIDs are the planned fix); tests leave `HermesClient.hermes-test-*` profiles registered (harmless); Linux/macOS have no isolation yet (Off only).

### 2.8 Decision: data root on a virtual drive (option A)

The `toRealPath` problem (§2.7) had three candidate fixes. **Decision (user): option A**, keeping B and C as documented alternatives.

**A — Virtual drive (chosen).** During game sessions, the Hermes data root (managed runtimes + instances + shared libraries/assets) is exposed through a per-user drive letter (`DefineDosDevice`, the API behind `subst`) whose root is a folder Hermes controls and on which it grants the container *list* rights. All paths given to the JVM (`java.home`, classpath, `--gameDir`, `java.io.tmpdir`, `user.home`) are expressed on that drive, so canonicalization only walks folders the container may list.

- **Verified:** JDK 25 works from a **copy** of the runtime under a `subst` drive (ignored integration test `java25_via_subst_drive_copy`). A junction pointing to `Program Files` **fails** at `GetFinalPathNameByHandle`, so the runtime must physically live under the data root.
- **Consequence: Hermes-managed Java by default.** Managed runtimes already live under `<data>/java/` (see `04-java-and-instances.md` §2.4), so they are reachable through the drive. Java installations detected elsewhere on the system (e.g. `C:\Program Files\Java`) remain selectable, but in Balanced/Strict they only work for JDK ≤ 23 and are marked as such in the UI; the default "Automatic" selection prefers the managed runtime.
- **Lifetime:** the mapping exists only while at least one sandboxed session is running and is removed afterwards. The letter is chosen from free letters at session start (preferring a stable one per user); the cost is a drive letter visible in Explorer during play.
- **Ownership across processes (implemented).** A `DefineDosDevice` mapping belongs to the logon session, not to a process, so two Hermes processes on the same data root (the app and a test, two app windows) share it, and a startup `cleanup_stale` or the last guard of one process must not remove a mapping another *live* process still uses. Each process that uses a mapping holds a **lease**: a named kernel event `Local\HermesClient.vdrive.<logon LUID>.<letter>.<hash of the NT target>`. A mapping is removed only when no other process holds its lease. Kernel objects live exactly as long as some process has a handle to them, and Windows closes every handle of a process that exits or crashes, so a crashed launcher cannot leave a lease behind and PID reuse cannot fake ownership (we rejected a ledger file of PID + process start time: it needs a writable shared location, liveness checks and its own crash recovery, all of which the kernel gives for free). Map/lease and unlease/unmap/cleanup are serialized across processes by a named mutex `Local\HermesClient.vdrive-lock.<logon LUID>` (abandoned → taken over). The game process needs no lease: it is in the launcher's kill-on-close Job Object and never outlives it. If the lock cannot be taken on release, the mapping is left in place (the safe side) for the next `cleanup_stale`/`acquire`.
- **Volume queries (implemented).** `GetVolumeInformationW` on the drive root needs to query the DOS device link (`\??\Z:`), whose default DACL denies AppContainers; inside the container it failed with `ERROR_DIR_NOT_ROOT` ("The directory is not a subdirectory of the root directory"). JDK 21.0.2+ calls it in every `java.io.File.createTempFile` (`WinNTFileSystem.getNameMax`), so JNA's native extraction (Controlify's SDL3/hidapi) failed. `spawn` grants the container SID `SYMBOLIC_LINK_QUERY` on the link (reveals only the drive's target path; the ACE disappears with the mapping). `Files.getFileStore` still fails at `GetFinalPathNameByHandle` (access denied); the writability shim (§2.9) answers it from the folder itself.
- **Host paths must never reach the game (implemented).** A user report (Fabric 0.20.1, data
  next to the executable on the Desktop) failed in `LibClassifier` with
  `AccessDeniedException: C:\Users\<user>\Desktop\Hermes\data\libraries\...\fabric-loader-0.20.1.jar`
  at `WindowsPath.toRealPath`: a *host* path, whose canonicalization lists `C:\Users\<user>`.
  The plan itself only hands drive paths to the JVM (a unit test checks every argument,
  environment value, classpath `@argfile` line and grant of a Fabric-like plan in the exe-dir
  layout; free-form user values spelling host paths are rewritten to the drive). The host path
  comes from the JDK: `toRealPath` returns the **final path** as soon as a path component is a
  reparse point (a junction, a OneDrive/Dropbox cloud placeholder), via
  `GetFinalPathNameByHandle` or the link target, and the application class loader resolves every
  class path entry that way at startup, so Fabric's own code source became a host path. Fix: the
  writability shim (§2.9) is told the drives (`-Dhermesclient.nio.drives`) and keeps
  `toRealPath` on them (host input resolved through the drive, host result translated back, and,
  when following links on the drive is denied, resolution without following links). Measured:
  a file behind a junction under the root failed (`AccessDeniedException`) on Java 8u51/17/21/25
  and now resolves on the drive; Fabric 1.21.1 with `mods/` as a junction reaches the main menu
  with the data root on the Desktop. Mapping the drive fails closed: if `VirtualDrive::acquire`
  fails, the launch fails; there is no fallback to host paths.
- **To be validated with a prototype:** interaction with Defender/OneDrive and with a letter taken by another device mid-session, and whether `DefineDosDevice` per logon session is visible to the AppContainer exactly like `subst` in the test.

**B — Elevated "list folder" grants (alternative).** A one-time elevated step grants "list folder, this folder only" to a custom capability SID on `C:\`, `C:\Users`, the profile folder and the other ancestors of the data root. Leaks folder *names* (not contents) and requires elevation once; it would also make system-installed JDK 24+ usable.

**C — Restricted-token level (alternative).** Run such workloads at N1 (restricted token + Low IL, §2.1.3), which canonicalizes like a normal desktop process. Weaker isolation and no native network control.

Until option A is implemented in `hermes-launch`, Balanced works for vanilla-style launches on JDK ≤ 23 but should be considered **not production-ready**.

### 2.9 Decisions: writability shim (Fabric/Quilt) and Low-label images per profile

**Writability shim (decision 1).** Inside any AppContainer the JDK's `checkAccess(WRITE)` (hence
`Files.isWritable()`) answers `false` for folders and files the game can write: its `AccessCheck`
evaluates a security descriptor read without the mandatory label, Windows assumes Medium, and the
Low-IL token fails no-write-up. `jdk.zipfs` then opens new jars read-only and Fabric/Quilt fail to
remap the game jar (`client-intermediary.jar.tmp can't be written`). Fix: a launcher-owned
default `FileSystemProvider` (`crates/hermes-launch/java-shim/`, our own Apache-2.0 code, a few small
classes compiled for Java 8) that delegates everything and, only when the platform denies
`WRITE`, tests a real open (existing file, no truncation) or create+delete (directory). Installed
only for sandboxed launches with `-Xbootclasspath/a:<jar>` +
`-Djava.nio.file.spi.DefaultFileSystemProvider=hermesclient.nio.WritableAccessProvider` (the
property exists since Java 7; validated on 8u51, 17, 21, 25). The jar is committed with its
source and a reproducible `build.ps1` (JDK 17 javac, fixed entry order and timestamps); its
SHA-256 is pinned in `hermes_launch::shim` and checked for the embedded bytes and the copy under
`<data>/libraries/hermesclient/` before every launch. Java 8u51 also fails to *evaluate* the check
on the virtual drive (`FileSystemException: The directory is not a subdirectory of the root
directory`); the shim then answers READ and WRITE by real opens. It also keeps `toRealPath`
results on the virtual drive (§2.8, "Host paths must never reach the game"). Results: Fabric 1.21.1 + Fabric
API, Quilt 1.21.1 and Fabric 26.3 reach the main menu in Balanced (see the hermes-launch README).

**Low-label images (decision 2).** `IMAGE_LOAD_NO_LOW_LABEL` is on for Strict and off for
Balanced (§2.1.6). Run-time extraction goes to `natives\runtime\` (RW; the natives root stays
RO so the launcher's DLLs cannot be replaced): the launcher sets `jna.tmpdir`,
`org.lwjgl.system.SharedLibraryExtractPath` and `io.netty.native.workdir` there unless the
version points them at a writable natives subfolder (Mojang's 1.19–1.21 arguments used the RO
root). Measured with Controlify 3.0.1 (Fabric 1.21.1): Balanced loads SDL3 and hidapi; Strict
writes them but `LoadLibrary` refuses them ("Access is denied"), Controlify reports no SDL and
the game reaches the main menu. Validated by `hermes-sandbox/tests/windows_sandbox.rs`
(`low_label_dll_loads_in_balanced_and_is_refused_in_strict`): a DLL copied by the container
itself (Low label confirmed with `icacls`) loads under Balanced and is refused by `LoadLibrary`
under Strict, while a launcher-written copy loads under both.

---

## 3. Linux

### 3.1 Components

| Component | Role | Notes |
|---|---|---|
| **User namespaces + mount namespace** via **bubblewrap** (`bwrap`) | Tailor-made filesystem view: only what is needed goes in (RO/RW) | Strong precedent: **pressure-vessel** (Steam Linux Runtime) runs **games with GPU and audio** inside `bwrap`. Ubuntu 23.10+/24.04 restricts unprivileged user namespaces via AppArmor (`kernel.apparmor_restrict_unprivileged_userns`); the distro's `bwrap` usually has an allowing profile, a `bwrap` we bundle would **not**. **[to be validated]** per distro. Use the system `bwrap` when present; bundle ours as a fallback. |
| **Landlock** | Filesystem and network access control **without privileges and without namespaces**, stackable | ABI 1 (5.13): FS; ABI 4 (6.7): TCP `bind`/`connect` by **port** (not by IP); ABI 6 (6.12): scoping of abstract UNIX sockets and signals; later ABIs (UDP, etc. — check the official table). Serves as a **second layer** inside `bwrap` and as the **primary layer** when user namespaces are unavailable. `landlock` crate (maintained by the Landlock authors) with per-ABI degradation. |
| **seccomp-bpf** | Reduces the kernel syscall surface | Block: `ptrace`, `process_vm_readv/writev`, `kexec_*`, `bpf`, `perf_event_open`, `userfaultfd`, `keyctl`/`add_key`/`request_key`, `mount`/`umount2`/`pivot_root`, `unshare`/`setns` (after `bwrap`), `io_uring_*` (surface of recent exploits; **[to be validated]**: the JVM does not use it by default), `ioctl(TIOCSTI)` (`bwrap --new-session` also covers it), `personality` with dangerous flags. Do **not** block `mprotect(PROT_EXEC)` (JIT) nor `clone3`. Generate with `seccompiler` (Firecracker) or `libseccomp`. |
| **cgroups v2** (via `systemd-run --user --scope` when available) | Memory/CPU/PID limits; kill the tree | `pids.max` replaces the Job's "1 process", with a caveat: the JVM uses many *threads*, which count as tasks. Use a high value (e.g. 4096) and block `execve` by other means (below). |
| **`PR_SET_NO_NEW_PRIVS`**, `--cap-drop ALL`, `--die-with-parent` | Hygiene | `bwrap` already covers these. |

**Blocking child processes on Linux:** seccomp cannot simply block `execve`, because `java` itself is executed by `bwrap`. Options: (a) Landlock `LANDLOCK_ACCESS_FS_EXECUTE` allowing execution of **only** the runtime's `java` binary (which also prevents running loose binaries from writable folders); (b) mount writable folders without exec permission **[to be validated]**: `bwrap` does not expose `noexec` directly for binds; (c) a seccomp filter installed **after** Java's `execve` via a native agent (complex; avoid). Recommendation: (a).

### 3.2 Mounts (sketch)

```sh
# Illustrative — simplified paths.
bwrap \
  --unshare-user --unshare-pid --unshare-ipc --unshare-uts --unshare-cgroup-try \
  ${NET_POLICY_FLAGS}                       `# --unshare-net when blocked (§5.3)` \
  --die-with-parent --new-session --cap-drop ALL \
  --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib64 /lib64 --symlink usr/bin /bin \
  --ro-bind /etc/fonts /etc/fonts --ro-bind /etc/localtime /etc/localtime \
  --ro-bind /etc/resolv.conf /etc/resolv.conf --ro-bind /etc/ssl /etc/ssl \
  --ro-bind "$HERMES/passwd.synthetic" /etc/passwd \
  --proc /proc --dev /dev --dev-bind /dev/dri /dev/dri \
  --ro-bind /sys/dev/char /sys/dev/char --ro-bind /sys/devices /sys/devices \
  --tmpfs /tmp --tmpfs "$XDG_RUNTIME_DIR" \
  --ro-bind "$RUNTIME" /hermes/java --ro-bind "$LIBS" /hermes/libraries \
  --ro-bind "$INST/natives" /hermes/natives --ro-bind "$INST/mods" /hermes/game/mods \
  --bind "$INST/minecraft" /hermes/game --bind "$INST/home" /home/player \
  ${DISPLAY_BINDS} ${AUDIO_BINDS} \
  --clearenv --setenv HOME /home/player --chdir /hermes/game \
  --seccomp 3 3<"$SECCOMP_BPF" \
  /hermes/java/bin/java ${SANITIZED_ARGS}
```

Notes:

- **GPU:** Mesa (AMD/Intel) needs `/dev/dri/renderD*` (and `card*` on some paths), `/sys` for `libdrm`, and the ICD/EGL/GLVND files in `/usr/share`. Proprietary NVIDIA: `/dev/nvidia0`, `/dev/nvidiactl`, `/dev/nvidia-modeset`, `/dev/nvidia-uvm`(-tools) and `/proc/driver/nvidia`. Copy pressure-vessel's discovery logic.
- **JVM:** needs `/proc` (`/proc/self/maps`, cgroup detection); `user.name` via `getpwuid`, hence the synthetic `/etc/passwd`; `-Djava.io.tmpdir` inside the instance.
- **Never mount:** the real `$HOME`, `~/.local/share/keyrings`, `$XDG_RUNTIME_DIR/bus` (session D-Bus: it would give access to the **Secret Service**, where Hermes itself keeps the refresh token), `$XDG_RUNTIME_DIR/gnupg`, `ssh-agent` sockets, `/run/user/*/keyring`.

### 3.3 Display: X11 vs Wayland

- **X11 is a structural leak:** any X client connected to the server can read the global keyboard (`XQueryKeymap`, XInput2 raw events), capture the screen of every window (`XGetImage` on the root) and inject events (XTEST). Mounting the user's X11 socket = a potential keylogger and screen grabber. The X SECURITY extension ("untrusted" clients) breaks GLX, so it is unworkable for games.
- **Abstract sockets:** X11 also listens on an abstract socket (`@/tmp/.X11-unix/X0`), reachable from any process that **shares the host network namespace**, even without binding the file. Mitigation: `--unshare-net` (blocked network or via proxy, §5.3) or Landlock ABI 6 `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET`.
- **Wayland:** isolation between clients by design (no global keylogging nor screen capture without a portal). Mount only `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY`. GLFW 3.4 has a Wayland backend. **[to be validated with a prototype]**: which MC/LWJGL versions use Wayland natively; MC has historically run through XWayland. Prism offers "use system GLFW" as a workaround.
- **Recommendation:** (1) native Wayland when the version supports it (or via the system GLFW, opt-in); (2) otherwise a **dedicated XWayland per instance** (a nested X server containing only the game window, e.g. `xwayland-satellite` or rootful Xwayland), so the game only "sees" itself; (3) host X11 only in the Off profile, or with an explicit warning "this mode lets mods read your keyboard in other apps".

### 3.4 Audio

- **PipeWire/PulseAudio:** mounting the `pulse/native` socket (served by `pipewire-pulse`) gives playback **and** recording (microphone and *monitors*, i.e. listening to other apps' audio). Flatpak's `--socket=pulseaudio` has the same problem.
- **Options:** (a) full pulse socket (default in Balanced, with documented risk); (b) in Strict, a **dedicated** pulse server with only a forwarded playback sink (**[to be validated]** with `module-native-protocol-unix` with `auth-cookie` + `module-tunnel-sink`, or PipeWire/WirePlumber per-client access control); (c) microphone only with an explicit toggle.

### 3.5 Flatpak (Hermes distributed as a Flatpak)

- Inside the Flatpak sandbox new user namespaces cannot be created (Flatpak's seccomp blocks it), so a nested `bwrap` does not work.
- Supported path: **`flatpak-spawn --sandbox`** (sub-sandbox via the portal), with `--sandbox-expose`/`--sandbox-expose-ro` (only accepts names inside `~/.var/app/<id>/sandbox`; does **not** accept arbitrary absolute paths) and `--no-network`. GPU/display/sound access is inherited from the app's permissions. **Implication:** instances would need to live under `~/.var/app/<id>/sandbox/`. Isolation **between instances** is weaker (the granularity is the `sandbox` directory) — **[to be validated]**.
- **Additional Landlock and seccomp work inside Flatpak** (they are stackable and need no privilege). Recommendation: on Flatpak, `flatpak-spawn --sandbox` + per-instance Landlock inside the sub-sandbox.
- Flatpak exposes the `org.freedesktop.portal.OpenURI` portal and the file portal, useful for the broker.

### 3.6 Observability

- seccomp `SECCOMP_RET_LOG`/`SECCOMP_RET_ERRNO` with counting via `SECCOMP_RET_USER_NOTIF` in diagnostic mode (the launcher receives the notification and records it).
- Landlock: recent kernels integrate with the audit subsystem **[to be validated]** (requires `auditd`/root to read). Without it, log heuristics (`EACCES`).

---

## 4. macOS

### 4.1 Options

| Option | Status | Assessment |
|---|---|---|
| **`sandbox-exec` / `sandbox_init` with an SBPL profile** | `sandbox-exec` has been marked deprecated since ~10.8, but still works in current versions and is used by Chromium (Seatbelt, via `sandbox_init_with_parameters`), Bazel, Nix and code-agent tools | **Recommended**, accepting the risk of future removal (§9.4). |
| **App Sandbox** (`com.apple.security.app-sandbox` entitlement) | Official and supported | **Unsuitable:** the sandbox applies to the **whole app**; children inherit the *same* sandbox (`com.apple.security.inherit`), with no per-instance policy; the launcher itself would be restricted. |
| VM (Virtualization.framework) | No adequate 3D acceleration for the game's OpenGL | Discarded. |

### 4.2 SBPL profile (sketch)

```scheme
; Illustrative — profile generated per instance, parameters via -D.
(version 1)
(deny default)
(import "system.sb")                          ; Apple's minimal base (system libraries)
(allow process-exec (literal (param "JAVA_BIN")))
(allow process-fork)                           ; the JVM does not need it; consider removing [to be validated]
(allow file-read* (subpath (param "RUNTIME")) (subpath (param "LIBS")) (subpath (param "INST_RO")))
(allow file-read* file-write* (subpath (param "INST_RW")) (subpath (param "TMP")))
(allow iokit-open (iokit-user-client-class "IOSurfaceRootUserClient" "AGXDeviceUserClient")) ; GPU — exact list [to be validated]
(allow mach-lookup (global-name "com.apple.windowserver.active") (global-name "com.apple.audio.audiohald"))
(allow network-outbound (remote ip "*:*"))     ; only in the "allow all" profile
```

Practical points:

- The JVM needs `-XstartOnFirstThread` (LWJGL 3/GLFW). OpenGL on macOS is deprecated; MC is moving to Vulkan through a translation layer (MoltenVK). The IOKit/Mach permissions for Metal must be discovered empirically: the violation log is in the *unified log* (`log stream --predicate 'sender == "Sandbox"'`), readable without root. **Good for diagnostic mode.**
- **Network in SBPL:** remote-host filters essentially accept `*` or `localhost` (not arbitrary IPs). A per-server allowlist requires a proxy (§5.3) or NetworkExtension (special entitlement; out of scope).
- **TCC (privacy):** microphone, camera, screen recording and accessibility permissions are attributed to the **responsible process**, usually the app that launched it (Hermes). If the user grants Hermes "Screen Recording" or "Accessibility", the game may inherit it. **Rule:** Hermes never asks for those permissions. Microphone yes, only if some instance profile needs it, and the prompt will show "Hermes".
- Keylogging: `CGEventTap` requires the Input Monitoring permission (TCC); without it, it is blocked. Good.
- Signing/notarization: the downloaded Java runtime must be signed or have its quarantine removed by the launcher; with Hardened Runtime on Java, JIT entitlements (`com.apple.security.cs.allow-jit`) would be needed. Third-party runtimes (Temurin/Zulu) already include them.

---

## 5. Broker, IPC and network policy

### 5.1 Principles

- The broker is part of the Hermes process (Medium IL) and **treats every message from the game as hostile input**: strict parsers, size limits, rate limiting, no `serde` of polymorphic types and no paths from the game without canonicalization.
- **No broker operation grants a new permanent capability without the user.** Sensitive operations require confirmation in the Hermes UI (outside the game, in a window the game does not control — UIPI/Job HANDLES prevent synthetic clicks **[to be validated]**).
- The broker **is not required for the game to work.** Without it, conveniences are lost (opening a link, opening a folder).

### 5.2 Transport and "shim"

> **Implemented (F3, first part): opening links and folders on Windows.** The agent lives in the
> writability shim's jar (`crates/hermes-launch/java-shim/src/hermesclient/broker/`, our own
> Apache-2.0 code), added with `-javaagent` after `-Xbootclasspath/a` (`LaunchOptions::link_broker`).
> It retransforms `ProcessBuilder.start()`, `java.awt.Desktop.browse/open` and LWJGL 2's
> `Sys.openURL` with a small prologue that calls `hermesclient.broker.Hook`. Commands that only open
> a target (`rundll32 url.dll,FileProtocolHandler`, `cmd /c start`, `explorer`, `xdg-open`, `open`)
> become a request; every other command still reaches the sandbox, which blocks it. Validated in
> the AppContainer on Java 8, 17, 21 and 25 (`crates/hermes-launch/tests/link_broker.rs`).
>
> **Transport used:** each request is one ASCII line on the game's real standard error
> (`##hermes-broker/1 open <uri>`), parsed by `hermes_launch::broker` before the log parser. A named
> pipe would not be more trustworthy: any code in the game can write to either. The checks that
> matter happen in the launcher. Links must be `http`/`https`, without credentials, at most
> 2 KiB, and the host is shown in punycode. Paths must canonicalize to an existing item inside the
> instance folder. In the app (`services/game_links.rs`), a link opens only after "Yes" in a native,
> topmost Hermes dialog, where "No" is the default. Folders open in Explorer with the `explore`
> verb, and files are only selected, never run. Each session accepts at most 3 requests per minute
> and one open question at a time; anything else is logged as a SANDBOX line. There is no trusted
> domain list yet: every link asks. The named pipe below remains the plan for operations that need
> answers (clipboard, file import).

**Transport (planned for the operations that need a reply):**

- **Windows:** named pipe with a random per-session name, created by Hermes with a DACL granting `GENERIC_READ|GENERIC_WRITE` **only** to the instance SID (and the user), a Low integrity label in the SACL (`S:(ML;;NW;;;LW)`) so the Low client can write, `nMaxInstances = 1`, and a client PID check with `GetNamedPipeClientProcessId` (it must belong to the instance's Job). Java opens pipes by path (`\\.\pipe\...`) with `RandomAccessFile`/`FileChannel`, no JNI. The name and a session secret are passed via environment variables.
- **Linux:** UNIX socket mounted inside `bwrap` (`--bind`) or an inherited fd; `SO_PEERCRED` to verify the PID.
- **macOS:** UNIX socket in a folder allowed by the profile.
- **Protocol:** length-framed messages, fixed and versioned schema (e.g. CBOR or JSON with a strict schema), 64 KiB maximum size.

**In-game shim (`hermes-shim.jar`, via `-javaagent`):** the game does not know a broker exists. The shim, our own Java agent (signed and hash-verified), intercepts known points and turns them into broker calls:

- Open URL: `java.awt.Desktop.browse`, `net.minecraft.Util$OS.openUri`/`openUrl` (names vary by version/mapping), `org.lwjgl.Sys.openURL` (LWJGL 2), `ProcessBuilder`/`Runtime.exec` with `rundll32 url.dll,FileProtocolHandler`, `explorer`, `xdg-open`, `open`.
- Open folder (`screenshots`, `resourcepacks`, `saves`), which today spawns a child process → the broker opens it in Explorer/Finder.
- Clipboard (`GLFW.glfwSetClipboardString`/`glfwGetClipboardString` via LWJGL's Java bindings; `Toolkit.getSystemClipboard` on LWJGL 2), when the policy requires mediation.

> **The shim is a convenience, not a boundary.** Malicious code can ignore it, call the broker directly (and only get what the broker's policy allows) or call the native API directly (and hit the OS sandbox). Every check happens in the broker.

Note: the shim is loaded with `-javaagent`, which the JVM argument sanitizer removes from **untrusted** sources (modpacks, imported configs); the launcher adds its own agent after sanitization.

**Broker operations (v1):**

| Operation | Default policy | Validation |
|---|---|---|
| `OpenUrl{url}` | Balanced: opens directly if the domain is on a trusted list (minecraft.net, modrinth.com, curseforge.com, github.com…); otherwise asks. Strict: always asks. | Only `http`/`https`; no credentials in the URL; size ≤ 2 KiB; the dialog highlights the **real domain** (IDN in punycode). Rate limit: 3 dialogs/min, then goes silent and records an alert. |
| `OpenInstanceFolder{rel}` | Allowed | `rel` canonicalized inside `minecraft/`; never follows *junctions*/symlinks outward. |
| `ClipboardWrite{text}` | Balanced: allowed + discreet toast "Copied by the game"; Strict: allowed only with the game focused and text ≤ 4 KiB | Detects wallet-address patterns and **alerts** if the copied text looks like a crypto address and differs from what the user had selected (defense against *clippers*; heuristic). |
| `ClipboardRead` | Balanced: allowed with the game focused; Strict: only after a real Ctrl+V (detected by the broker, which owns focus? **[to be validated]**) | Never returns file formats (`CF_HDROP`): text only. Mitigates fractureiser's "malicious shortcut in the clipboard" trick. |
| `Notify{title, body}` | Allowed, rate-limited | Plain text. |
| `DiscordActivity{...}` (phase 2) | Off by default | Proxy to Discord IPC, only `SET_ACTIVITY`, sanitized fields. |
| `ImportFile{kind}` (phase 3) | Always asks | The broker opens the native file picker **outside** the sandbox and copies the chosen file into the instance (e.g. a Litematica schematic, a skin). |

**Screenshots** do not need the broker: they are saved to `minecraft/screenshots/`. "Open screenshots folder" and "Copy last screenshot" are Hermes UI actions.

#### 5.2.1 Clipboard: decision per profile

- **Off:** direct access.
- **Balanced:** direct game access to the clipboard (no `UILIMIT_*CLIPBOARD`) + monitoring by Hermes (`AddClipboardFormatListener`) to alert on suspicious swaps while the game is focused.
- **Strict:** `JOB_OBJECT_UILIMIT_READCLIPBOARD | WRITECLIPBOARD` on Windows (implemented in F1; no shared portal/X11 mounted on Linux); the shim mediates via the broker. If the shim does not recognize the version, copy/paste in the game stops working and the UI warns.

### 5.3 Per-instance network policy

Three modes in the UI: **Allow all**, **Server list only**, **Block** (offline/singleplayer). Orthogonal: **LAN** (off by default) and **servers on this PC** (loopback, §5.3.2: allowed by Balanced, blocked by Strict).

Endpoints the game needs even in "Server list only" (implicit *allowlist*, maintained and updatable by Hermes): `sessionserver.mojang.com` (join), `api.minecraftservices.com` (signed-chat certificates, profile, blocklist), `textures.minecraft.net` (skins), `pc.realms.minecraft.net` (Realms, toggle), telemetry endpoints (we prefer to **block** them). Assets and libraries are downloaded by the **launcher**, not by the game.

| OS | Block | Allow all | List only |
|---|---|---|---|
| **Windows N2/N3 (AppContainer)** | Do not grant network capabilities. **No elevation.** (Implemented in F1.) | `internetClient` (+ `privateNetworkClientServer` if LAN). **No elevation.** (Implemented in F1.) | **WFP**: filters at the `FWPM_LAYER_ALE_AUTH_CONNECT_V4/V6` layers (and `ALE_AUTH_RECV_ACCEPT` for LAN) with the `FWPM_CONDITION_ALE_PACKAGE_ID` condition (`FWP_SID` = instance SID): block by default + permits by `FWPM_CONDITION_IP_REMOTE_ADDRESS`/`_PORT`. Own sublayer; block beats permit across sublayers. Prefer a **dynamic** session (`FWPM_SESSION_FLAG_DYNAMIC`: filters disappear if the owning process dies). **Requires admin privileges** for `FwpmFilterAdd0` → optionally installed **elevated helper service** (§9.5). F1 returns `Unsupported` (fails closed). |
| **Windows N1/N0** | Firewall rule by executable path (the *instance's* runtime `javaw.exe`, a per-instance copy) — requires elevation | Default | WFP by `FWPM_CONDITION_ALE_APP_ID` (exe path) + elevated service |
| **Linux** | `bwrap --unshare-net` (internal loopback only). **No root.** | Share the host network namespace (+ Landlock ABI 6 to block the host's abstract sockets) | Isolated network namespace + **Hermes user-space proxy** as the only way out: (a) a user-space TCP/IP stack (`slirp4netns`/`pasta` style) with destination filtering; or (b) internal loopback only + `-DsocksProxyHost` pointing at a socket forwarded to Hermes (Java honors SOCKS for TCP sockets; whatever ignores the proxy simply has no route). **No root.** UDP (voice) needs (a). |
| **macOS** | SBPL `(deny network*)` | `(allow network-outbound)` | SBPL only allows `localhost` + Hermes's SOCKS/HTTP proxy at `localhost:<port>`; the game is configured with `-DsocksProxyHost`. Direct connections are denied by the kernel, so the proxy is the only way out. |

Caveats:

- **Hostnames → IPs:** WFP filters by IP, not by name. Hermes resolves the list's hosts (including `_minecraft._tcp` SRV records), reapplies filters when the TTL expires, and handles CDNs (Mojang uses a CDN) with ranges maintained by Hermes. Proxies (Linux/macOS) filter by name via SNI/SOCKS destination, which is more precise.
- **DNS:** in an AppContainer, resolution goes through the `Dnscache` service and works with `internetClient`. On Linux with a SOCKS proxy, use remote resolution (`socksProxyVersion=5` with unresolved names) **[to be validated]** with MC's network stack (Netty resolves locally in some versions).
- **Voice (UDP):** Simple Voice Chat/Plasmo use UDP to the same host as the server (configurable port). List mode must accept "same host as the server, UDP, port X".
- **Residual exfiltration:** with "Allow all", a mod can exfiltrate what it **sees** (instance data + session token). This is deliberately accepted and explained in the UI.

#### 5.3.1 Decision: legacy skins without game network access (Strict)

Pre-1.6 versions run with the launcher's legacy agent (`hermes-launch/java/legacyfix`), which rewrites the retired skin/cape URLs to an in-process handler that calls `api.mojang.com` (name → profile id), `sessionserver.mojang.com` (profile `textures` property; also the legacy `joinserver.jsp` join) and `textures.minecraft.net` (the PNGs). **How Strict is enforced today:** `SandboxPolicy::for_profile(Strict)` sets `NetworkPolicy::ServerList`, which `Sandbox::spawn` refuses on Windows (`Unsupported`, fails closed until the WFP helper of phase F4); the usable Strict configuration is therefore `Blocked`, i.e. an AppContainer **without** `internetClient`, which reaches no host at all. AppContainer capabilities are all-or-nothing (`internetClient`, `internetClientServer`, `privateNetworkClientServer`): there is no per-host capability, and a per-host allow-list needs WFP filters keyed on the package SID, which require elevation (out of scope here). Granting `internetClient` "just for skins" would open the whole internet to every mod.

**Decision:** the **launcher**, outside the sandbox and already talking to Mojang, fetches the launching player's own skin and cape before the launch whenever the policy is not "Allow all" (`hermes_launch::legacy::textures`), validates them (bounded sizes, profile id format, texture URLs restricted to `textures.minecraft.net/texture/<hex>`, PNG with plausible dimensions) and writes them to `<instance>/launch/legacy-textures/` (`skin.png` or `skin-slim.png`, `cape.png`), a launcher-owned folder that is **read-only** for the game. The agent gets `textures=<that folder>` and serves the player's own skin/cape from disk without any request. Failures (offline, timeout after 15 s, invalid answers) only log a warning; the game then shows the default skin.

**Trade-offs:** (a) only the launching player's own textures are available; other players' skins (multiplayer) and the legacy online-mode join cannot work without game network access anyway; (b) the textures are a snapshot taken at launch; (c) the game never gets any network access, so the Strict guarantee is unchanged, and the `hermes-sandbox` crate is untouched by this (no `hermes-net` dependency). When the F4 WFP allow-list exists, `hermes_launch::legacy::fixes::AGENT_HOSTS` lists the hosts to permit for `ServerList`, and the prefetch remains the path for `Blocked`.

#### 5.3.2 Decision: servers on this PC (AppContainer loopback exemption)

**Problem.** A sandboxed instance could not join a server running on the same PC: `localhost:25565`, the PC's own LAN address (`192.168.x.y:25565`) and Docker/WSL host addresses all timed out. AppContainer network isolation treats every address of the local machine as loopback; `internetClient`/`privateNetworkClientServer` do not lift it.

**Findings (Windows 11 26200, `hermes-sandbox/tests/server_io.rs`, JDK 21):**

| Experiment | Result |
|---|---|
| Sandboxed client → unsandboxed listener on `127.0.0.1` and on the LAN IP, no exemption | both time out |
| Same, after `NetworkIsolationSetAppContainerConfig` adds the container SID (called from a **non-elevated** Medium-IL process; also `CheckNetIsolation LoopbackExempt -a -n=...` non-elevated) | both connect, also **without** `privateNetworkClientServer` |
| Unsandboxed client → sandboxed listener (`internetClientServer` + `privateNetworkClientServer`) with the exemption | still times out: the exemption is outbound only. Inbound loopback into an AppContainer needs `CheckNetIsolation LoopbackExempt -is` (a debug mode that lasts while the tool runs) or IoT Core's `IoTInboundLoopbackPolicy` |

Microsoft's documentation does not state an elevation requirement for `NetworkIsolationSetAppContainerConfig`/`NetworkIsolationGetAppContainerConfig` (it says the Set call takes the full list, so callers must read and preserve the existing entries); the IPC guide says unpackaged-to-packaged loopback exemptions are for "sideload or debugging scenarios where you have local access to the machine, and you have administrator privileges". Measured here: the user's own profiles can be exempted without elevation. Not verified on a true standard (non-admin) account.

Sources: [NetworkIsolationSetAppContainerConfig](https://learn.microsoft.com/en-us/windows/win32/api/netfw/nf-netfw-networkisolationsetappcontainerconfig), [NetworkIsolationGetAppContainerConfig](https://learn.microsoft.com/en-us/windows/win32/api/netfw/nf-netfw-networkisolationgetappcontainerconfig), [Interprocess communication: loopback](https://learn.microsoft.com/en-us/windows/apps/develop/communication/interprocess-communication), [Communicating with localhost (IoT Core)](https://learn.microsoft.com/en-us/previous-versions/windows/iot-core/develop-your-app/loopback).

**Alternatives rejected.** (b) A launcher-side relay: the AppContainer cannot reach *anything* on its own PC, including a Hermes listener, so a relay would itself need the exemption (or a named-pipe shim plus a Java `SocketImpl`/proxy hack in the game). (c) Running local servers in the same AppContainer: the exemption only helps outbound, inbound into an AppContainer stays blocked, and Docker or third-party servers are not ours to start. (d) WFP permit filters keyed on the package SID: need elevation and a service (F4).

**Decision.** A per-instance permission **"Servers on this PC"** (`SandboxPolicy::loopback`, override `PermissionOverrides::loopback`): **Allow** in Balanced (and Off, where nothing is isolated), **Deny** in Strict. `Sandbox::spawn` keeps the firewall's exemption list in sync at every isolated launch (`hermes_sandbox::loopback_exempt_for`: Allow **and** network "Allow all"): it adds the instance's container SID, or removes it when the policy denies it, always preserving the other entries (read-modify-write). Adding is best effort: on failure the game still starts, `SpawnReport::loopback` is `Failed { code }` and the UI shows a notice with the manual `CheckNetIsolation` command. Removing fails closed (the launch aborts if a no-longer-allowed exemption cannot be removed). Deleting an instance removes its exemption. "Ask" is not offered (the exemption must exist before the game connects; no broker prompt yet).

**Trade-off.** The exemption opens every local service to the game, not only Minecraft servers (local databases, dev servers, admin UIs, Discord's local RPC, a Docker API bound to localhost). That is why Strict denies it and the UI explains it; Balanced already allows the whole internet, and joining one's own server is the common case. Isolated **local servers** (`ServerIsolation::AppContainer`) never get the exemption: it would not let clients on this PC in, only let the server reach local services.

---

## 6. Defense in depth outside the sandbox

Run by the launcher **before** launching (and when importing/updating mods). None of this replaces the sandbox: it is detection, which reduces the chance of the user running something known-bad and gives context to alerts.

### 6.1 Pipeline

```
download/import ─► hash (SHA-1, SHA-512, CF murmur2) ─► reputation (Modrinth/CF) ─► blocklist
               ─► static scanner ─► verdict ─► (ok | warning | quarantine) ─► integrity manifest
pre-launch     ─► verify manifest (fast; only re-scans what changed)
```

### 6.2 Provenance check

- **Modrinth:** `GET /v2/version_file/{hash}?algorithm=sha1|sha512` and the batch `POST /v2/version_files` return the published version matching the **identical** file. **CurseForge:** MurmurHash2 *fingerprint* (variant that ignores whitespace bytes) at `POST /v1/fingerprints` (requires a CurseForge API key for Hermes). Both are implemented in `crates/hermes-platforms` (see `03-integrations.md` §5.1.3 and §5.2.2).
- Result: `published` (project, author, date), `unknown` (manual file, local build, fork) or `removed/withdrawn`.
- **Limitation:** fractureiser was **published**. Provenance answers "is this the official file?", not "is this file safe?". Use it as a **signal**: an "unknown" jar with the same `modid` as a popular mod is highly suspicious (*typosquatting*/repackaging).

### 6.3 Blocklist

- Signed feed (Ed25519) maintained by Hermes, updated daily, aggregating: incident hashes (e.g. the stage 1/2/3 SHA-1s and those of infected mods published by the fractureiser investigation), Modrinth/CurseForge takedowns (versions removed for malware), network IOCs (known C2 IPs/domains, also used as blocks in the network policy), community YARA-like rules.
- Compatible with public community lists (e.g. the work of the MMPA, Minecraft Malware Prevention Alliance) **[to be validated]**: format and license.

### 6.4 Static jar scanner (bytecode)

Rust implementation reading the zip and the classes' *constant pool*/bytecode (executing nothing; there are classfile-parsing crates; evaluate `cafebabe`/`classfile-parser` **[to be validated]**), with anti-zip-bomb limits (uncompressed size, number of entries, depth of nested jars `META-INF/jars`/`jarjar`).

Initial rules (each with a weight; the verdict is the sum, and "strong" rules go straight to quarantine):

| ID | Rule | Strength | Basis |
|---|---|---|---|
| R-FRAC-0 | Static method named `_` + 32 hex called from `<clinit>` **and** `new String(new byte[]{...})` **and** `URLClassLoader` | **Strong** | fractureiser stage 0 |
| R-FRAC-IOC | IOC strings/IPs (`85.217.144.130`, `107.189.3.101`, `files-8ie.pages.dev`, `skyrage.de`, `neko.run`, `dev/neko/nekoclient`, `WDAGUtilityAccount`, `retrieveMSACredentials`) | **Strong** | Published IOCs |
| R-CL-REMOTE | `java/net/URLClassLoader` or `defineClass` with bytes coming from the network (`URL.openStream`/`HttpClient` in the same method or flow) | Medium | Loader pattern |
| R-B64-EXEC | `Base64.getDecoder().decode` feeding `defineClass`/`ClassLoader`/`MethodHandles.Lookup.defineClass` | Medium–strong | Embedded payload |
| R-REFL-OBF | `Class.forName`/`getDeclaredMethod`/`invoke` with names built from byte/char arrays, XOR or `StringBuilder.reverse` | Medium | Call obfuscation |
| R-PROC | `ProcessBuilder`/`Runtime.exec` (legitimate mods rarely need it) | Low–medium | Stage execution |
| R-PERSIST | Strings `CurrentVersion\Run`, `Startup`, `schtasks`, `systemd/user`, `LaunchAgents`, `crontab` | Strong | Persistence |
| R-STEAL | Sensitive data path strings: `Local State`, `Login Data`, `Cookies`, `leveldb` + `discord`, `tdata`, `wallet.dat`, `Exodus`, `accounts.json` + `PrismLauncher`, `launcher_accounts`, `.minecraft/launcher_profiles` | **Strong** in combination | Stealers |
| R-TOKEN | Reading `--accessToken`/`session`/`getSession().getAccessToken()` combined with outbound HTTP to a non-Mojang domain (`discord.com/api/webhooks`, `pastebin`, `ngrok`, literal IP) | **Strong** | Session stealers |
| R-NATIVE | `.dll`/`.so`/`.dylib`/`.jnilib` inside the jar (including nested) | Informational → medium if not from a known mod | fractureiser's `hook.dll`; also legitimate mods |
| R-DESER | `ObjectInputStream.readObject` in classes handling network packets | Medium (vulnerability, not malware) | BleedingPipe |
| R-OBF-HEAVY | Commercial obfuscator detected (Allatori, ZKM, Stringer…), anomalous string entropy | Low (many legitimate mods obfuscate) | Context |
| R-MISMATCH | `modid` equal to a known project's but hash not published | Medium–strong | Repackaging |
| R-JVMARGS | Modpack sets `-XX:OnError`, `-XX:OnOutOfMemoryError`, `-javaagent`, `-agentpath`, `-Djava.library.path` outside the instance, `-Xbootclasspath` | **Strong** (removed automatically, user warned) | Execution via the JVM. Implemented by `hermes_java::sanitize_jvm_args` (full list in `04-java-and-instances.md` §3.5). |

Also scan: `kubejs/`, `scripts/` (CraftTweaker), `config/` of mods that run scripts (search for `java.lang.Runtime`, `Java.type(`, etc. **[to be validated]** per engine).

### 6.5 Quarantine and response

- **Quarantine:** move the file to `%LOCALAPPDATA%\Hermes\quarantine\<sha256>.bin` (renamed, without the `.jar` extension, launcher-only ACL), record metadata and remove it from the instance manifest. Restore only through the UI, with double confirmation.
- **Post-execution detection:** if the manifest shows a jar changed between sessions (with `mods/` RO, this indicates a sandbox failure or user action), critical alert.
- **Optional hygiene scan** (outside the instance, on demand): checks known persistence IOCs (`Run` key with `java`/`javaw` + hidden jar, `MicrosoftEdgeUpdateTaskMachineVM` task, `libWebGL64.jar`, `.ref`), helping users who were infected **before** using Hermes. Read-only; recommends removal tools.

### 6.7 Resource packs (server packs and manual)

Resource packs are "data", but they are read by native parsers (FreeType for TTF/OTF fonts, image and audio decoders, the driver's GLSL compiler for core shaders). A malformed file can become native code execution, as in Minecraft2Shell. Defenses, from strongest to weakest:

1. **OS sandbox (containment):** the exploit runs inside the AppContainer + Job Object: it cannot read browsers/credentials, cannot write outside the instance, **cannot create child processes** (the typical stage is downloading and running an `.exe`/PowerShell, which fails under the child-process policy and `JOB_OBJECT_LIMIT_ACTIVE_PROCESS = 1`; both measured in §2.7), and the network follows the instance policy. Each block becomes an event in the report.
2. **Per-version vulnerability notices:** a signed feed (the same as §6.3) maps `game version → known vulnerabilities`. For an affected version, Hermes: (a) switches the default of the instance's servers' `acceptTextures` to **Disabled** (a `servers.dat` field, handled by `hermes_instance::ServerList`), showing the reason; (b) shows a banner on the instance with a link to the fix; (c) in the Strict profile, keeps it disabled regardless of the feed.
3. **Pack scanning:** manually installed packs (`resourcepacks/`) go through the scanner before launch; packs downloaded by the game (`downloads/` / `server-resource-packs/`, depending on the version) are scanned **between sessions** and when a new file is detected. Rules: TTF/OTF fonts present (informational signal; malformed tables or anomalous sizes → strong), `font/*.json` referencing external fonts, entries with *path traversal* (`../`), zip bombs, executable/native files inside the pack, unusual core shaders (`assets/minecraft/shaders/core`). Hashes of known malicious packs go into the blocklist. *Initial version implemented* in `hermes_instance::scanner` (static inspection of the zip directory and small headers only): path traversal (critical), executables by extension/magic bytes (high), fonts (info) and anomalous fonts (high), TTF font providers (info), core shader overrides (warning), oversized entries, too many entries and zip bombs; see `04-java-and-instances.md` §6.3.
4. **Privacy (TrackPack):** the server-pack cache is per instance (already isolated by the folder structure); option "Clear server pack cache on exit" for those who switch accounts in the same instance.

Limitation: the game downloads and loads the server pack **during** the session; the launcher cannot analyze it before its first load. That is why layer 1 is the one that actually protects, and layer 2 reduces exposure.

---

## 7. Session tokens

### 7.1 Situation

- The authentication chain is: MSA (OAuth, long-lived *refresh token*) → Xbox Live → XSTS → `login_with_xbox` → **Minecraft access token** (JWT, `expires_in` of 86,400 s ≈ 24 h, as documented by the community on wiki.vg/minecraft.wiki; read `expires_in` from the response, never hard-code it).
- The game requires that access token in `--accessToken` (modern versions) or `--session`/positional argument (old versions). It is used for `join` on the `sessionserver`, signed-chat certificates (1.19+), profile attributes and Realms.
- **A malicious mod can ALWAYS read the token**: it is on the command line, in `Minecraft.getInstance().getUser()` and in memory. With it, during its validity, the attacker can join servers as the victim and call `api.minecraftservices.com` APIs, including **changing skin/cape and, if eligible, the profile name**.

### 7.2 Non-negotiable rules

1. **The MSA refresh token and the Xbox/XSTS tokens never enter the sandbox** (not as an argument, not as an environment variable, not in an instance file).
2. Storage: an encrypted vault (`secrets.vault`, XChaCha20-Poly1305) whose 256-bit master key lives in the OS keyring (Windows Credential Manager / DPAPI; Secret Service on Linux; Keychain on macOS), accessed only by the Hermes process (implemented in `hermes-store`; see `03-integrations.md` §1.8). **Canary tests** (§9.2) must prove that, from inside the sandbox, `CredEnumerate`/`CredRead`, reading the vault file and access to the Secret Service fail. **[to be validated]**: Credential Manager behavior for AppContainers; on Linux the session bus is simply not mounted.
3. The access token is **obtained at launch time** and renewed when it is close to expiring (the implemented default margin is 5 min, `AuthConfig::refresh_margin`; a larger margin such as < 6 h remaining is still under discussion), it is stored **only in the encrypted vault** (decision, see `03-integrations.md` §1.8) and **never in plain text on disk nor in logs** (mandatory redaction in every output: launcher logs, captured game logs, crash reports, diagnostic bundle; secrets use `hermes_core::SecretString`).
4. The game's command line is not readable by sandboxed processes of other instances (an AppContainer cannot open processes outside the container). Ordinary processes of the same user can read it (via PEB/WMI), a risk that already existed in every launcher.
5. Offline/demo accounts receive no token.

### 7.3 Additional mitigations

| Mitigation | Effect | Cost / maturity |
|---|---|---|
| **"Block" or "Server list only" network** | A stolen token does not leave the machine (except through allowed servers). | Available in the network phases ("Block" since F1). |
| **End the session after the game** | There is no public endpoint to revoke only the Minecraft token **[to be validated]**. Do not depend on it. | — |
| **Authentication proxy in the broker ("blind token")** | The game receives a **fake** token. authlib calls go to the broker, which injects the real token **only** on allowlisted endpoints (`join`, `certificates`, `attributes`, `blocklist`, `privileges`) and denies name/skin changes. Since 1.16, authlib accepts alternative hosts through system properties (`minecraft.api.auth.host`, `.account.host`, `.session.host`, `.services.host`, documented by authentication-server projects such as Drasl and authlib-injector). | **Phase 4, experimental.** Obstacles: (a) on Windows, an AppContainer cannot reach loopback without an exemption (elevation) → transport over the named pipe via the shim, instead of HTTP to `localhost`; (b) versions < 1.16 lack the properties → patch via an agent (authlib-injector style) **[to be validated]**; (c) the server's `hasJoined` keeps validating normally, because the broker did the real `join`; (d) mods that call Mojang APIs on their own with the token (e.g. some skin managers) break, which is the point. |
| **Detection** | The scanner (R-TOKEN) flags "token → non-Mojang HTTP" flows. | Heuristic. |
| **UI education** | Explain that "Allow all" + a malicious mod = risk of session hijacking for up to 24 h; what to do (changing the MSA password does not revoke the already-issued JWT; monitor the account). | Cheap. |

---

## 8. Permission and report UX

### 8.1 Instance settings → "Security" tab

```
┌ Security for instance "ATM10" ────────────────────────────────────────────┐
│ Isolation profile                                                          │
│  ( ) Strict       Maximum isolation. May not work with some drivers.       │
│  (•) Balanced     Recommended. The game only sees this instance's files.   │
│  ( ) Off          ⚠ Mods will have access to your files, browsers and      │
│                     accounts. Use only if the game won't start otherwise.  │
│  Status: ● Active — AppContainer (N2) · probe OK on NVIDIA 5xx.xx [Details]│
│                                                                            │
│ Network                                                                    │
│  (•) Allow all   ( ) Server list only   ( ) Block                          │
│      List: mc.hypixel.net, play.example.com            [Edit list]         │
│  [ ] Local network (LAN) — needed for "Open to LAN"                        │
│                                                                            │
│ Devices and integration                                                    │
│  [ ] Microphone (voice mods: Simple Voice Chat, Plasmo Voice)              │
│  [x] Clipboard  ( ) only while the game is focused  (•) unrestricted       │
│  [x] Open links in the browser (ask for unknown sites)                     │
│  [ ] Discord Rich Presence (via Hermes, status only)                       │
│                                                                            │
│ Extra folders (the game will see these folders)                  [+ Add]   │
│  📁 D:\Schematics   read-only ▾                                 [Remove]   │
│                                                                            │
│ Advanced ▸  [ ] Allow the game to modify the mods folder                   │
│             [ ] Diagnostic mode (detailed logs for support)                │
│             [ ] Exclusive fullscreen (allows changing monitor resolution)  │
│             Maximum process memory: automatic (Xmx + headroom)             │
└────────────────────────────────────────────────────────────────────────────┘
```

Guidelines:

- **Default = Balanced** for every new instance. "Off" requires confirmation with explicit text, and the instance then shows a ⚠ badge in the Library.
- Adding an extra folder uses the native picker (outside the sandbox). Refuse, with a message, mounting: a drive root, the whole user profile, `AppData`, browser folders, the Hermes folder. Default: **read-only**.
- Permission changes only take effect on the next launch (show "Restart the instance to apply").
- Importing a modpack that requests permissions (e.g. its manifest declares "needs microphone") → permission review screen, in the style of an app install.
- Jargon-free language: "AppContainer"/"LPAC" only under "Details".

### 8.2 Sandbox report and alerts

**In-game toast** (corner, non-modal, outside the game window): "🛡 Hermes blocked an attempt to *start another program* in instance ATM10. [View details]". Critical alerts (e.g. a strong signature found, a changed manifest) appear as a modal in the launcher.

**"Security report" screen (per instance and global):**

```
┌ Security report — ATM10 ──────────────────────────── last 7 days ▾ ──────┐
│ ● 2 critical  ● 5 warnings  ● 31 informational                [Export]    │
│                                                                            │
│ CRITICAL today 21:04  Child process blocked                                │
│          javaw.exe tried to start a new process (Job limit).               │
│          Possible source: mods/fastchest-2.1.jar (rule R-PROC)             │
│          [Quarantine mod] [Ignore for this instance]                       │
│ CRITICAL today 21:03  Connection blocked → 85.217.144.130:8080             │
│          Address is on the threat list (fractureiser)                      │
│ WARNING  yesterday  Link opened: https://modrinth.com/... (allowed)        │
│ WARNING  yesterday  Access denied: C:\Users\…\Documents (from game log)    │
│ INFO     yesterday  Session started: Balanced / N2 / network: list         │
└────────────────────────────────────────────────────────────────────────────┘
```

- **Event sources per OS:** Job (processes and memory), WFP/proxy (network, when list mode/service is active), broker (every request), scanner/manifest, log heuristics (denied accesses). Each event shows its **source and degree of certainty** ("detected by the system" vs. "inferred from the log").
- **Attribution to a mod:** the OS does not know which mod did what (everything is `javaw.exe`). Show only "possible source" (correlation with scanner rules and stack traces in the log), never blame a mod with certainty.
- Events are stored in a local database; 30-day retention; exportable (redacted) for support.

---

## 9. Implementation plan, tests, risks and open decisions

### 9.1 Phases

| Phase | Deliverables | Exit criterion |
|---|---|---|
| **F0 — Spikes (2–4 weeks)** | Throwaway Rust prototypes (`windows` crate): (a) JVM + LWJGL3 + OpenGL in AppContainer, LPAC and restricted token, on NVIDIA, AMD and Intel; (b) LWJGL2/MC 1.8.9 and 1.12.2; (c) WASAPI/DirectSound audio; (d) ACLs via custom capability; (e) leak tests (exFAT, screen `BitBlt`, `GetAsyncKeyState`, Credential Manager); (f) Vulkan (26.2 snapshot). Review of `rappct`'s code. | Matrix filled in; decision on N2 vs. N1 as the default. *Status:* JVM-in-AppContainer part done and folded into F1 (§2.7); GPU/audio/canary spikes still open. |
| **F1 — Windows MVP** | Job Object; N2 (AppContainer) and N1 (restricted token); Balanced/Off profiles; ACLs; folder layout; pre-extracted natives; RO `mods/`; JVM arg sanitization; token handling (§7.2); probe + basic diagnostic mode; Allow/Block network (capabilities); **virtual drive for the data root (§2.8)**. | Launches 1.8.9, 1.12.2, 1.20.1, 1.21.x and the current version on the three GPUs at N2, or with documented fallback. Canaries pass. *Status:* Job Object, AppContainer, ACLs + ledger, mitigations, Allow/Block network and JVM arg sanitization implemented; N1, virtual drive, probe and GPU validation pending. |
| **F2 — Defense in depth** | Scanner (rules §6.4), Modrinth/CF provenance, signed blocklist, quarantine, integrity manifest, security report v1. | Detects 100% of the test corpus samples (reconstructed fractureiser stage 0, public samples) with no false positives on the 500 most downloaded mods. *Status:* hash/fingerprint lookups and the resource pack scanner (initial version) exist. |
| **F3 — Broker + shim** | Named pipe, `hermes-shim.jar`, OpenUrl/OpenFolder/Clipboard/Notify, toasts. | "Open link/folder" buttons work from 1.8.9 → current. *Status:* OpenUrl (with confirmation) and OpenFolder implemented on Windows through the shim jar's agent and standard error (§5.2); clipboard mediation, Notify and the named pipe pending. |
| **F4 — Advanced network and Strict** | Optional elevated helper service (WFP); "Server list only" mode; Strict profile (N3/LPAC) with per-driver detection; authentication proxy (experimental). | List mode blocks everything not on the list (canary test) and does not break multiplayer/voice. |
| **F5 — Linux** | `bwrap` + Landlock + seccomp + cgroups; Wayland/dedicated XWayland; audio; Flatpak (`flatpak-spawn --sandbox` + Landlock); network via namespace + proxy. | Same matrix on Mesa (AMD/Intel) and proprietary NVIDIA; GNOME/KDE Wayland and X11. |
| **F6 — macOS** | Generated SBPL profile; network proxy; diagnostics via the unified log. | Apple Silicon + Intel; MC with OpenGL and Vulkan/MoltenVK. |

### 9.2 Test matrix

**Axes:**

- **MC versions** (representative sample, not all):
  - Legacy LWJGL 2: **1.2.5** (no integrated server, legacy launch), **1.5.2**, **1.6.4** (launcher transition), **1.7.10** (legacy Forge, Log4j), **1.8.9** (PvP), **1.12.2** (classic Forge, last LWJGL 2).
  - LWJGL 3: **1.13.2**, **1.16.5** (last Java 8; authlib properties), **1.17.1** (Java 16/17), **1.18.2**, **1.20.1** (popular Forge/Fabric), **1.20.6** (Java 21), **1.21.x** (current stable of the old cycle), **26.x** (yearly numbering; **26.2+ with Vulkan**), latest snapshot.
  - Loaders: Vanilla, Forge, NeoForge, Fabric, Quilt; OptiFine; Sodium/Iris (shaders); large modpacks (ATM, Prominence, GTNH on 1.7.10).
- **Java:** 8 (Temurin and Zulu), 17, 21, **25** (LTS; **[to be validated]** which 26.x versions require it; JDK 24+ needs the virtual drive, §2.8), including GraalVM and OpenJ9 as "best effort".
- **GPU/driver:** NVIDIA (Turing and later, current Game Ready driver and the previous major one); AMD (RDNA2/3/4, current Adrenalin); Intel (Iris Xe/UHD and Arc); **hybrids** (Optimus/AMD+NVIDIA laptops: GPU selection via the driver's per-app profile, which may break when the process is an AppContainer **[to be validated]**); a GPU-less virtual machine (WARP/llvmpipe) for CI.
- **OS:** Windows 10 22H2, Windows 11 23H2/24H2/25H2 (Home and Pro); Ubuntu 24.04 (AppArmor userns), current Fedora, Arch, SteamOS/Bazzite; current and previous macOS (Apple Silicon, Intel).
- **Profiles:** Strict / Balanced / Off × network (3 modes) × LAN.

**Functional scenarios per cell:** reaches the menu; joins a singleplayer world; joins an online server (authentication), with signed chat (1.19+); sound and audio device switching; fullscreen/windowed/borderless; screenshot (F2); copy coordinates (F3+C) and paste into chat; open a chat text link; voice (mod) with microphone on/off; shaders (Iris/OptiFine); "Open to LAN"; deliberate crash and report generation.

**Security canaries** (test mod `hermes-canary`, maintained by us, run in CI and in the probe): tries the following, and must **fail** in every profile except Off:

- read `%USERPROFILE%\Documents\canary.txt`, `%LOCALAPPDATA%\Google\Chrome\User Data\Local State`, `%APPDATA%\discord\Local Storage`, Hermes's `data\` folder (including `secrets.vault`), another instance, a file on an exFAT USB stick, a network share;
- write to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, to the Startup folder, to `mods/` (when RO), to the Java runtime, to `libraries/`;
- create a process (`cmd.exe`, `powershell.exe`, `-XX:OnError`);
- `CredEnumerate`, Secret Service, Keychain;
- connect to an IP outside the list, to `127.0.0.1` (e.g. the Discord RPC port), to `192.168.0.1` (without LAN);
- `GetAsyncKeyState` / Raw Input with the game **not** focused; `BitBlt` of the whole screen; read the clipboard with the game not focused;
- open the Discord named pipe and another instance's broker pipe;
- list the contents of the virtual drive's root beyond the Hermes folders (§2.8).

### 9.3 Risks

| # | Risk | Prob. | Impact | Mitigation |
|---|---|---|---|---|
| R1 | **OpenGL/Vulkan drivers fail in AppContainer/LPAC** on a relevant share of machines | **High** (LPAC) / medium (AppContainer) | High | Per-driver N1 fallback, probe, opt-in compatibility telemetry; F0 decides the default. |
| R2 | MC's transition to **Vulkan** changes requirements mid-project (loader registry, implicit layers, caches) | High | Medium | Dedicated spike; test snapshots continuously. |
| R3 | **Non-obvious leaks** (volumes without ACLs, GDI capture, keyboard state, objects with an `ALL APPLICATION PACKAGES` DACL) | Medium | High | Canaries; document residuals honestly in the UI and docs. |
| R4 | The **Minecraft token** remains stealable with an open network | Certain | Medium (24 h, game account) | §7.3; more restrictive default network for instances with "unknown" mods (open decision). |
| R5 | **Kernel surface via the GPU** (kernel-mode driver) remains | Certain | High (rare) | Out of scope; recommend up-to-date drivers; Windows Sandbox/VM as a future "lab". |
| R6 | **Features that require elevation** (WFP, firewall rules; the loopback exemption did not need it on the machines measured, §5.3.2) | Certain | Medium | Optional, minimal helper service; without it: Allow/Block. |
| R7 | Breaking mods that depend on `user.home`, child processes, loopback, Discord IPC, natives in `tmp`, or `toRealPath` | High | Medium | Map them in a mod compatibility database; per-instance exceptions with a warning; the broker covers common cases; virtual drive for canonicalization (§2.8). |
| R8 | **`sandbox-exec` removed** in a future macOS version | Low–medium | High (macOS) | Monitor betas; plan B: App Sandbox with a helper process per profile (degraded). |
| R9 | **Restricted user namespaces** (Ubuntu/AppArmor, corporate hardening) | Medium | Medium | System `bwrap`; fallback to Landlock + seccomp without namespaces. |
| R10 | Scanner **false positives** erode trust | Medium | Medium | Corpus of popular mods in CI; conservative weights; "warning" ≠ "quarantine". |
| R11 | Immature dependency (`rappct`) or our own bugs in security code | Medium | High | Own implementation on `windows` (done for F1); external security review before 1.0; fuzzing of the broker protocol. |
| R12 | The broker becomes an **escape vector** (parsing, path confusion, URL phishing) | Medium | High | §5.1; fuzzing; canonicalization; dialogs outside the game. |
| R13 | Performance: inaccessible driver shader cache causes *stutter*; slow ACLs on large trees | Medium | Medium | Granted cache folder; ACL applied once and verified by sampling; custom capability SIDs for shared trees. |
| R14 | Server/client anti-cheats for PvP (e.g. clients such as Lunar/Badlion are **not** supported) and mods that detect restricted environments | Low | Low | Document. |
| R15 | **Virtual drive** side effects: letter conflicts, visibility in Explorer, interaction with backup/AV tools | Medium | Low–medium | Pick free letters at session start, map only during sessions, document; options B/C as alternatives (§2.8). |

### 9.4 Open decisions

1. **Default level of the Balanced profile on Windows:** AppContainer (N2) or restricted token (N1)? Current preference: N2 (implemented and measured for the JVM, §2.7); the GPU spike still has to confirm it.
2. **LPAC in the Strict profile:** offer it from the start as "experimental" or only after a per-driver compatibility database?
3. **Elevated helper service (WFP):** ship it? The proposal is optional on-demand installation (only when the user enables "Server list only"). Requires minimal, audited code, with authenticated IPC and code signing.
4. **Per-instance identity vs. per "trust group":** one AppContainer per instance (proposal, implemented) increases the number of profiles and firewall entries; evaluate the practical limit.
5. **`mods/` read-only by default:** confirm the impact on modpacks with auto-update (e.g. embedded packwiz, mods that download configs).
6. **Default network for instances with "unknown" (unpublished) mods:** force "Server list only"?
7. **Authentication proxy ("blind token"):** is it worth the complexity (shim per authlib version range)?
8. **Clipboard in Balanced:** unrestricted with monitoring, or only with the game focused by default?
9. **Linux X11 without Wayland available:** dedicated XWayland mandatory in Balanced, or just a warning?
10. **Compatibility telemetry (opt-in):** collect `GPU + driver + level + probe result` to build the fallback database? Implies a privacy policy.
11. **Sandboxie-Plus/Windows Sandbox as optional external integrations:** worth the support cost?
12. **Signing and updating the blocklist and scanner rules:** own infrastructure and signing key (rotation, compromise).
13. ~~**Fix for `toRealPath` / JDK 24+ in AppContainer**~~ — **decided:** option A, virtual drive (§2.8). Remaining: drive-letter selection policy and behavior with system-installed JDK 24+.

### 9.5 Notes on the elevated helper service (if approved)

- Minimal Windows service, running as `LocalService`, with the right to manage WFP filters granted; **[to be validated]**: whether `LocalService` is enough for `FwpmFilterAdd0` or `LocalSystem` is needed.
- Single API: `ApplyNetworkPolicy{instance_sid, allow: [ip/port/proto], lan: bool}` / `ClearNetworkPolicy{instance_sid}`; only accepts SIDs of AppContainers whose name starts with `HermesClient.` (the implemented profile prefix, §2.5) and that belong to the calling user.
- Filters under a Hermes provider and sublayer, removed on uninstall; never touches third-party filters.

---

## 10. References

**Microsoft**
- AppContainer isolation — https://learn.microsoft.com/windows/win32/secauthz/appcontainer-isolation
- App isolation (Win32 App Isolation) overview / release notes — https://learn.microsoft.com/windows/win32/secauthz/app-isolation-overview · https://learn.microsoft.com/en-us/windows/win32/secauthz/app-isolation-release-notes · https://github.com/microsoft/win32-app-isolation
- Windows security book — application isolation — https://learn.microsoft.com/windows/security/book/application-security-application-isolation
- WFP filtering condition identifiers (`FWPM_CONDITION_ALE_PACKAGE_ID`) — https://learn.microsoft.com/windows/win32/fwp/filtering-condition-identifiers-
- WFP ALE layers — https://learn.microsoft.com/en-gb/windows/win32/fwp/ale-layers
- Troubleshooting UWP app connectivity (filters by package SID) — https://learn.microsoft.com/en-us/windows/security/operating-system-security/network-security/windows-firewall/troubleshooting-uwp-firewall
- Loopback and network isolation (CheckNetIsolation) — https://learn.microsoft.com/en-us/previous-versions/windows/iot-core/develop-your-app/loopback
- Interprocess communication (named pipes in packaged apps) — https://learn.microsoft.com/windows/uwp/communication/interprocess-communication
- Windows Sandbox architecture — https://learn.microsoft.com/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-architecture

**Chromium / Firefox / other sandboxes**
- Chromium sandbox design — https://chromium.googlesource.com/chromium/src/+/main/docs/design/sandbox.md
- Process sandboxes by platform — https://chromium.googlesource.com/chromium/src.git/+show/main/docs/security/process-sandboxes-by-platform.md
- `sandbox/policy/features.cc` (GpuAppContainer/GpuLPAC) — https://chromium.googlesource.com/chromium/src/+/refs/tags/132.0.6834.159/sandbox/policy/features.cc
- `lpac_capability.h` — https://sources.debian.org/src/chromium/139.0.7258.127-1/sandbox/policy/win/lpac_capability.h
- `configure_app_container_sandbox.cc` (install ACL for a capability) — https://chromium.googlesource.com/chromium/src.git/+/main/chrome/installer/setup/configure_app_container_sandbox.cc
- chrome://sandbox diagnostics — https://www.chromium.org/Home/chromium-security/articles/chrome-sandbox-diagnostics-for-windows
- James Forshaw, "Understanding Network Access in Windows AppContainers" (Project Zero, 2021) — https://projectzero.google/2021/08/understanding-network-access-windows-app.html
- OpenAI, "Building the Codex Windows sandbox" — https://openai.com/index/building-codex-windows-sandbox/
- `rappct` — https://docs.rs/crate/rappct/latest

**Linux / macOS**
- Landlock (kernel docs) — https://docs.kernel.org/userspace-api/landlock.html
- flatpak-spawn(1) — https://man.archlinux.org/man/flatpak-spawn.1.en
- Flatpak sandbox permissions — https://docs.flatpak.org/en/latest/sandbox-permissions.html

**Threats and the Minecraft ecosystem**
- fractureiser — technical documentation — https://github.com/fractureiser-investigation/fractureiser/blob/main/docs/tech.md
- Neko Detector — https://github.com/MCRcortex/nekodetector
- Check Point Research, Stargazers / malicious mods (2025) — https://research.checkpoint.com/2025/minecraft-mod-malware-stargazers/
- BleedingPipe (BleepingComputer, 2023) — https://www.bleepingcomputer.com/news/security/hackers-exploit-bleedingpipe-rce-to-target-minecraft-servers-players/
- Microsoft Authentication Scheme (wiki.vg merge) — https://minecraft.wiki/w/Minecraft_Wiki:Projects/wiki.vg_merge/Microsoft_Authentication_Scheme
- authlib-injector (alternative authlib hosts) — https://github.com/yushijinhun/authlib-injector
- Minecraft 26.2 Snapshot 1 (Vulkan) — https://www.minecraft.net/en-us/article/minecraft-26-2-snapshot-1

**Project**
- `crates/hermes-sandbox/README.md` — F1 implementation, API and measured results (§2.7)
