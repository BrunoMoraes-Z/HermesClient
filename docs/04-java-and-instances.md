# 04 — Java and Instances

> **Status:** technical draft, with Part A implemented in `crates/hermes-java` and most of Part B in `crates/hermes-instance`. Snippets are illustrative; "Implemented" notes point to the real code, which wins when they disagree.
> **Scope:** how Hermes Client detects, validates, downloads and configures Java runtimes, and how it creates and manages instances (content, servers, controls, play time).
> **Convention:** **[to be confirmed]** marks what has not been verified against a primary source or may change between versions. Sources are listed at the end of the document.
> **Verified on:** 2026-12-07. On that date the latest game release is 26.3 and 26.4 is in snapshots.

---

## Contents

- **Part A — Java**
  1. Detecting and validating Java installations
  2. Game version → Java version; automatic selection and managed download
  3. Runtime settings: memory, GC, JIT/CDS, arguments, environment, window, commands and GPU
  4. Settings inheritance: Global → Group → Instance
- **Part B — Instances**
  5. Creation, import and copy
  6. Content management
  7. Servers (`servers.dat`, ping, direct join)
  8. Controls (keybinds in `options.txt`)
  9. Other `options.txt` options
  10. Open decisions
- Appendix A — Proposed UI fields
- Sources

---

# PART A — Java

## 1. Detecting and validating Java installations

### 1.1 Principles

- **Cheap scanning, expensive validation.** First we gather candidates (paths to `java`/`javaw.exe`) from several sources. Then we validate each one by running the binary, with a timeout and a cache.
- **Cache by binary identity.** The key is the executable's `(canonical path, size, mtime)`. If nothing changed, we reuse the result and do not run Java again. This makes the selection screen instant. **Implemented:** `<data>/java/detected.json` (`DetectCache`, versioned, at most 512 entries).
- **Deduplication.** Use the canonical path, resolving symlinks, Windows junctions and `/etc/alternatives` on Linux. For example, `/usr/bin/java` points to `/usr/lib/jvm/...`. When the same binary is found by several sources, the first source wins (order: managed, registry, `JAVA_HOME`, common folders, user folders, `PATH`).
- **Detected Javas are read-only for the sandbox.** The runtime directory is mounted read-only inside the instance sandbox (see `02-sandbox.md`). On Windows, Balanced/Strict also require the runtime to live under the Hermes data root to work on JDK 24+ (virtual drive, `02-sandbox.md` §2.8), which is why **Hermes-managed runtimes are the default**.

### 1.2 Candidate sources — Windows

Prism Launcher (`launcher/java/JavaUtils.cpp`) searches `HKEY_CURRENT_USER` and `HKEY_LOCAL_MACHINE`, in both the 64- and 32-bit registry views, and treats each subkey (one per version) as an installation. We query the same keys (implemented in `hermes-java`'s `registry.rs`):

| Key (under `HKCU`/`HKLM`) | Value read | Note |
|---|---|---|
| `SOFTWARE\JavaSoft\Java Runtime Environment\<ver>` | `JavaHome` | Oracle/Sun JRE ≤ 8 |
| `SOFTWARE\JavaSoft\Java Development Kit\<ver>` | `JavaHome` | Oracle JDK ≤ 8 |
| `SOFTWARE\JavaSoft\JRE\<ver>` / `SOFTWARE\JavaSoft\JDK\<ver>` | `JavaHome` | Oracle 9+ |
| `SOFTWARE\AdoptOpenJDK\JRE` / `...\JDK` | `<ver>\hotspot\MSI` → `Path` | Legacy AdoptOpenJDK |
| `SOFTWARE\Eclipse Foundation\JDK` | `<ver>\hotspot\MSI` → `Path` | Old Temurin |
| `SOFTWARE\Eclipse Adoptium\JRE` / `...\JDK` | `<ver>\hotspot\MSI` → `Path` | Current Temurin |
| `SOFTWARE\Semeru\JRE` / `...\JDK` | `<ver>\openj9\MSI` → `Path` | IBM Semeru (OpenJ9) |
| `SOFTWARE\Microsoft\JDK` | `<ver>\hotspot\MSI` → `Path` | Microsoft Build of OpenJDK (64-bit only) |
| `SOFTWARE\Azul Systems\Zulu` | `InstallationPath` | Azul Zulu |
| `SOFTWARE\BellSoft\Liberica` | `InstallationPath` | BellSoft Liberica |

Besides the registry:

- **Fixed paths:** subfolders of `Java`, `Eclipse Adoptium`, `Eclipse Foundation`, `AdoptOpenJDK`, `Zulu`, `Microsoft`, `BellSoft`, `Amazon Corretto`, `Semeru` and `OpenJDK` under `%ProgramFiles%`, `%ProgramW6432%` and `%ProgramFiles(x86)%` (implemented). Prism only hard-codes `Java\jre{6,7,8}`; the rest is our addition, to cover zip installs that never touch the registry.
- **User folders:** `%USERPROFILE%\.jdks\*` (IntelliJ) and `%USERPROFILE%\scoop\apps\*jdk*\current` (Scoop) **[to be confirmed: Scoop layout]**.
- **Official launcher runtimes:** `%APPDATA%\.minecraft\runtime\**` and, for the Microsoft Store version, `%LOCALAPPDATA%\Packages\Microsoft.4297127D64EC6_8wekyb3d8bbwe\LocalCache\Local\runtime\**`. Prism searches recursively for `bin` folders; so do we.
- **`PATH`:** each entry + `javaw.exe`.
- **`JAVA_HOME`:** Prism does **not** use `JAVA_HOME` for detection; it removes it from the game process environment. We **list** `%JAVA_HOME%\bin\javaw.exe` as a candidate, labeled "JAVA_HOME", and **also remove** the variable from the game environment (see §3.8).
- **Hermes-managed runtimes:** `<data>/java/*` (each subfolder is a `JAVA_HOME`, see §2.4).
- **Override variable:** `HERMES_JAVA_PATHS` (OS path-list separator: `;` on Windows, `:` elsewhere), equivalent to Prism's `<LAUNCHER>_JAVA_PATHS` (implemented).

On Windows, use **`javaw.exe`** to launch the game, because it does not open a console. Use **`java.exe`** to validate, because we need to capture stdout/stderr. Both live in the same `bin` (implemented: `launch_binary_for` / `probe_binary_for`).

### 1.3 Candidate sources — Linux

Prism's list, which we adopt in full:

- `/usr/java/*`, `/usr/lib/jvm/*`, `/usr/lib64/jvm/*`, `/usr/lib32/jvm/*`
- `/usr/lib{,64}/openjdk-*`, `/opt/openjdk-*`, `openj9-*` (Gentoo); `/usr/lib/java*` (AOSC)
- `/opt/jdk/*`, `/opt/jdks/*`, `/opt/ibm/*`
- `/app/jdk/*` (Flatpak); with `$SNAP`, the same paths prefixed (Snap)
- `~/.jdks/*` (IntelliJ), `$SDKMAN_DIR/candidates/java/*` (default `~/.sdkman`), `$ASDF_DATA_DIR/installs/java/*` (default `~/.asdf`), `$GRADLE_USER_HOME/jdks/*` (default `~/.gradle`)
- `~/.minecraft/runtime/**`
- `java` on `PATH` (resolved via `which`) and `JAVA_HOME`

In each directory, try `bin/java`, `jre/bin/java` and `java`.

### 1.4 Candidate sources — macOS

- `/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/java` (and `.../Contents/Home/jre/bin/java` for Java 8)
- `~/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/java`
- `/System/Library/Java/JavaVirtualMachines/*` (Apple Java 6, legacy)
- `/Library/Internet Plug-Ins/JavaAppletPlugin.plugin/Contents/Home/bin/java` (Oracle JRE 8)
- SDKMAN and asdf, as on Linux; Homebrew at `/opt/homebrew/opt/openjdk*/` (arm64) and `/usr/local/opt/openjdk*/` (x64) (implemented; **[to be confirmed]**: Prism does not list Homebrew)
- `~/Library/Application Support/minecraft/runtime/**`
- **`/usr/libexec/java_home -V`** lists the registered JVMs, and `java_home -X` returns a plist. It is a cheap and reliable source, but it does not replace directory scanning: JVMs installed by SDKMAN/asdf do not show up in it (implemented: `parse_java_home_v`).

Note: on macOS, `/usr/bin/java` is a *stub* that, with no JVM installed, opens a dialog asking to install one. **Do not validate `/usr/bin/java` directly**; use `java_home`.

### 1.5 Validation

There are two strategies, which we combine:

**(a) Fast path: the `release` file.** Modern JDKs and JREs ship `<JAVA_HOME>/release` with lines such as `JAVA_VERSION="21.0.5"`, `IMPLEMENTOR="Eclipse Adoptium"` and `OS_ARCH="x86_64"`. It can be read without running anything and serves to pre-fill the UI. Some old JRE 8 builds lack the file or have incomplete fields **[to be confirmed]**, and the file can be wrong (e.g. in repackaged builds). That is why it is **not** authoritative (implemented: `read_release`/`parse_release`).

**(b) Authoritative validation: running Java.** Two variants:

1. **No helper file:**
   ```
   java -XshowSettings:properties -version
   ```
   The output goes to **stderr**, in the indented `    key = value` format. The interesting ones are `java.version`, `java.vendor`, `java.runtime.name`, `java.vm.name`, `os.arch`, `sun.arch.data.model` (32/64) and `java.home`. `-XshowSettings` exists since JDK 7. Multi-line values, such as `java.library.path`, come as extra indented lines and the parser must tolerate them.
2. **Own checker (like Prism):** a minimal `.class` that prints `key=value` for `os.arch`, `java.version` and `java.vendor` and exits with code 1 if one is missing. Prism's `JavaCheck.java` is about 20 lines. Compiled with `--release 8` (or `-target 1.6`, to detect Java 6/7), it runs on any JVM. The output is stable and independent of locale or changes to the `-XshowSettings` format.

**Implemented:** variant 1 (`probe_java` + `parse_show_settings`), with a **5 s timeout** (`PROBE_TIMEOUT`); exceeding it marks the candidate as "not responding". The probe runs without a console window, with a 1 MiB output cap per stream, and with the flag-injecting variables (`JAVA_TOOL_OPTIONS`, `_JAVA_OPTIONS`, `JDK_JAVA_OPTIONS`) removed from its environment. An own checker (embedded in the Hermes binary and extracted to `<data>/tools/HermesJavaCheck.class`) remains an option if `-XshowSettings` proves unreliable.

**Data normalization:**

| Data | Source | Normalization |
|---|---|---|
| Major version | `java.version` | `1.8.0_402` → 8; `17.0.2` → 17; `21` → 21; `25-ea` → 25 (`1.` prefix = old scheme) (implemented: `parse_major`) |
| Vendor | `java.vendor` (+ `java.vm.vendor`) | map to an enum: Oracle, Eclipse Adoptium, Azul, Microsoft, BellSoft, IBM/Semeru, Amazon (Corretto), Red Hat, Mojang runtime, other |
| Architecture | `os.arch` | `amd64`/`x86_64` → x64; `x86`/`i386`/`i686` → x86; `aarch64`/`arm64` → arm64 |
| Bitness | `sun.arch.data.model` | 32/64 (absent in some JVMs **[to be confirmed]**) |
| Implementation | `java.vm.name` | HotSpot or OpenJ9 (some `-XX` flags are HotSpot-only) |

**Extra architecture check without running anything (Windows):** read the PE header of `java.exe` (*Machine* field: `0x014C` x86, `0x8664` x64, `0xAA64` arm64). This lets us warn, without executing anything, about an x86 Java on an x64 machine or an x64 Java emulated on Windows on ARM.

**Derived warnings:**

- **32-bit Java:** the practical maximum heap is around 1–1.5 GB on Windows **[to be confirmed: exact limit]**. The implementation blocks `Xmx` above **1400 MiB** on a 32-bit JVM.
- **Architecture different from the OS:** x64 on Windows ARM runs emulated, and LWJGL natives must match the JVM's architecture, not the OS's. On macOS arm64, an x64 JVM runs under Rosetta 2 with worse performance.
- **OpenJ9:** HotSpot `-XX:` flags (GC presets) do not apply. The launcher emits no GC flags and adds a note.

### 1.6 Data model (illustrative; see `hermes_java::JavaInstall`)

```rust
struct JavaInstall {
    path: PathBuf,            // binary used to launch (javaw.exe / java)
    home: PathBuf,            // java.home
    major: u32,               // 8, 17, 21, 25...
    version: String,          // "21.0.5+11"
    vendor: String,           // raw java.vendor; mapped for display
    arch: Arch,               // X64 | X86 | Arm64 | Other(String)
    vm: VmKind,               // HotSpot | OpenJ9 | Other
    source: JavaSource,       // Managed | Registry | JavaHome | Common | User | Path
}
// The cache key (binary size + mtime) lives in DetectCache, not in JavaInstall.
```

---

## 2. Game version → Java version

### 2.1 Source of truth: the version JSON's `javaVersion`

Each version's *client.json* (downloaded via `version_manifest_v2.json`) has:

```json
"javaVersion": { "component": "java-runtime-delta", "majorVersion": 21 }
```

| Range (by game version) | `component` | `majorVersion` |
|---|---|---|
| up to 21w18a (includes every ≤ 1.16.5) | `jre-legacy` | 8 |
| 21w19a … 1.18-pre1 (1.17.x) | `java-runtime-alpha` | 16 |
| 1.18-pre1 … 22w17a | `java-runtime-beta` | 17 |
| 22w17a … 24w13a (1.19 – 1.20.4) | `java-runtime-gamma` | 17 |
| 24w14a … 1.21.11 (1.20.5 – 1.21.11) | `java-runtime-delta` | 21 |
| 26.1 Snapshot 1 onwards | `java-runtime-epsilon` | 25 |

There is also `java-runtime-gamma-snapshot` (17) in the runtime manifest, used by some snapshots **[to be confirmed: which ones]**.

- The `javaVersion` field was introduced in **20w45a**. Mojang retroactively published `jre-legacy`/8 in the JSONs of old versions served by piston-meta **[to be confirmed for every old version]**. **Fallback rule (implemented: `required_major`):** without `javaVersion` (third-party JSON, imported instances, old cached metadata), assume **8**.
- **Mod loaders may restrict further.** Forge ≤ 1.12.2 (LaunchWrapper) **only works on Java 8**: it casts the class loader to `URLClassLoader`, which breaks on Java 9+ (implemented: `requires_java8_only`). The loader metadata should declare a set of compatible majors, as Prism's meta does with `compatibleJavaMajors` **[to be confirmed: exact field name in Prism's meta]**. The effective rule is the **intersection** of the game's and the loader's requirements.

### 2.2 Compatibility rules

For an instance with requirement `R` (major) and a selected Java of major `J` (implemented: `check_compatibility`, typed `CompatIssue`s):

| Situation | Behavior |
|---|---|
| `J == R` | OK |
| `R == 8` and `J > 8` | **Blocks** with legacy Forge (LaunchWrapper, `Java8Only`); otherwise a **strong warning** (`NewerThanLegacy`). Old vanilla does run on newer Java in some cases, but it is not supported. |
| `R >= 16` and `J > R` | **Mild warning** (`Newer`, "usually works"). Vanilla usually accepts newer Java, but mods with old ASM/Mixin may break. |
| `J < R` | **Blocks** (`TooOld`): the JVM would fail with `UnsupportedClassVersionError`. |
| Architecture incompatible with the natives | **Blocks** (`ArchUnsupported`) or offers the right managed runtime. Emulated x64-on-ARM and 32-bit JVMs produce warnings (`Emulated`, `Bits32`). |

There must be an "Skip Java compatibility check" option (Prism has *Skip Java compatibility checks*). It is off by default, and enabling it writes a warning to the instance log.

### 2.3 Automatic selection

Preference order when the instance is on **"Automatic"** (implemented: `select_for`):

1. A Hermes-managed runtime with `major == R` and native architecture.
2. A Java detected on the system with `major == R`, native architecture and a known vendor. Among several, prefer the highest patch version. On Windows with the sandbox on, system Javas of major ≥ 24 are only usable with the virtual drive in place and a copy under the data root (`02-sandbox.md` §2.8), so the managed runtime is preferred.
3. If there is none: **offer a one-click download** (global default: "download automatically when needed" = on).

"Automatic" is resolved **at every launch**, not saved as a fixed path. That way, updating the managed runtime does not break instances. A manually chosen path stays fixed, and the launcher warns if the binary disappears.

### 2.4 Managed download

**Implemented** in `hermes-java` (`RuntimeInstaller`): Mojang first, Eclipse Adoptium (Temurin) as fallback, with safe extraction (zip/tar.gz with zip-slip checks and limits: 50,000 entries, 2 GiB total, 1 GiB per file).

**Provider 1 — Mojang (default).** The same runtime the official launcher uses.

- Index: `https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json` (also available on `launchermeta.mojang.com`).
- Structure: `{ <platform>: { <component>: [ { availability, manifest: {sha1,size,url}, version: {name, released} } ] } }`.
- Observed platforms: `windows-x64`, `windows-x86`, `windows-arm64`, `linux`, `linux-i386`, `mac-os`, `mac-os-arm64` and `gamecore` (empty).
- **Important gaps (verified on 2026-12-07):**
  - `mac-os-arm64` and `windows-arm64` have **no** `jre-legacy` (8), `java-runtime-alpha` (16) nor `java-runtime-beta`.
  - `windows-x86` has no `delta` (21) nor `epsilon` (25).
  - `linux-i386` only has `jre-legacy`.
  - There is no Linux arm64 platform. Linux aarch64 (Raspberry Pi, Asahi) needs another provider.
- Each runtime's manifest (`manifest.url`) lists `files: { "<relative path>": { type: "file"|"directory"|"link", executable, downloads: { raw: {sha1,size,url}, lzma?: {...} } } }`. Download each file (preferring `lzma` to save bandwidth), verify the **sha1**, apply the executable bit (Unix) and create the symlinks (`type: "link"`, `target` field, relevant on macOS and Linux **[to be confirmed]**).
- Installed version: written to `.hermes-runtime.json` inside the runtime folder (provider, component/major, version name such as `21.0.13.1-1`, install time).

**Provider 2 — Eclipse Adoptium (Temurin).** Used as a fallback and to cover the gaps.

- Available releases: `GET https://api.adoptium.net/v3/info/available_releases` (Dec 2026: LTS 8, 11, 17, 21, 25; latest 27).
- Latest build: `GET https://api.adoptium.net/v3/assets/latest/{major}/hotspot?architecture={x64|aarch64|x32}&image_type=jre&os={windows|linux|mac|alpine-linux}&vendor=eclipse`.
- Response: `binary.package.{link, checksum (sha256), size, name}` (zip/tar.gz) and `binary.installer` (msi/pkg; **do not use**, it installs system-wide). Also `release_name` and `version`.
- **Gap:** **there is no Temurin 8 aarch64 for macOS nor for Windows** (the API query returned nothing). Native Java 8 on Apple Silicon requires Azul Zulu.

**Provider 3 — Azul Zulu.** Implemented, installed only when the user picks it. Metadata API: `GET https://api.azul.com/metadata/v1/zulu/packages/?java_version={major}&os={windows|linux-glibc|macos}&arch={x64|i686|aarch64}&archive_type={zip|tar.gz}&java_package_type={jre|jdk}&latest=true&release_status=ga&availability_types=CA`, then `GET .../packages/{package_uuid}` for `sha256_hash` (the list does not carry it).

**User downloads (Settings → Java and memory).** The user picks Mojang, Temurin or Zulu and a major; `install_from` does not fall back to another provider. When several managed runtimes share a major, launches prefer imported, then Mojang, Temurin, Zulu (`list_managed_preferred`), so for instances in the default (managed) mode a download does not replace a runtime already installed for that major (`Auto` mode still picks the newest version); an instance uses a specific one by selecting it in its Java settings.

**On-disk layout (implemented):**

```
<data>/java/
  detected.json                          (validation cache, §1.1)
  mojang-21-windows-x64/                 (JAVA_HOME + .hermes-runtime.json)
  adoptium-21-windows-x64/
  adoptium-8-mac-os-arm64/
  .staging-<name>-<suffix>/              (in-progress install, swapped in atomically)
  .downloads/                            (archives being downloaded)
```

The folder name is `<vendor>-<major>-<os>-<arch>`. The `JAVA_HOME` may be nested inside it (e.g. `jre.bundle/Contents/Home` on macOS; `locate_java_home` finds it). On Windows, this folder is under the data root that is exposed through the virtual drive during sandboxed sessions (`02-sandbox.md` §2.8).

**Updates:**

- Check the index when the launcher starts (at most once a day) and before launching an instance that uses a managed runtime.
- Patch updates (same major) are **automatic** by default: the new version is downloaded into a staging sibling directory and swapped atomically when no instance is running with the previous one. The old one is deleted afterwards.
- Never update during play. Never change the major automatically.
- Garbage collection: runtimes not referenced by any instance (taking "Automatic" into account) can be removed from the "Manage Java" UI (`list_managed`).

---

## 3. Runtime settings

### 3.1 Memory (heap)

- **`-Xmx` (maximum)** and **`-Xms` (initial)**, in MiB in the UI. The launcher generates `-Xms{n}m -Xmx{n}m` (implemented: `memory_flags`; `Xms` is clamped to `Xmx`).
- **Automatic recommendation** (our heuristic, shown as "Recommended: X GB" next to the slider; not an official rule; implemented: `recommend_memory`):

| Profile (active mods) | Suggested Xmx |
|---|---|
| Vanilla / few performance mods (< 20) | 4 GB |
| Light modpack (20–80 mods) | 6 GB |
| Medium modpack (80–200 mods) | 8 GB |
| Heavy modpack (> 200 mods, or shaders + high-resolution resource packs) | 10 GB |

- **Limits (implemented):** never suggest more than 50% of physical RAM, and leave at least 4 GB free for the OS, shared GPU memory and the launcher; never suggest more than 12 GB with G1 (large heaps only lengthen scans and hide leaks; above that, suggest ZGC); the result is rounded down to a multiple of 512 MiB, minimum 512 MiB. With unknown RAM, only the mod-count heuristic applies.
- **Default Xms:** `min(Xmx, 1024)` MiB for the client (`default_min_memory`). Aikar's "Xms = Xmx" rule is meant for dedicated servers. On a desktop, reserving the whole heap from the start hurts the rest of the system, especially combined with `AlwaysPreTouch` (see §3.4).
- **Validations (implemented: `validate_memory`):** `Xmx < 512` → error; `Xms > Xmx` → error; `Xmx > physical RAM` → error; `Xmx > 75%` of RAM → warning (little RAM left); 32-bit JVM with `Xmx > 1400` → error **[to be confirmed: the exact limit]**; `Xmx > 12 GB` → warning (very large heap).
- **Mod count** for the heuristic: active files in `mods/` (without `.disabled`).

### 3.2 PermGen / Metaspace

- **PermGen** (`-XX:PermSize`, `-XX:MaxPermSize`) only exists up to **Java 7**. Java 8 ignores it with a warning ("support was removed in 8.0"). In newer JDKs the option has expired and produces **"Unrecognized VM option"**, which prevents the JVM from starting **[to be confirmed: the exact expiry version; behavior on 17 is caught by the validator in §3.5]**.
- Prism applies the PermGen field **only if Java is < 8**. We do the same (implemented): the launcher only emits `-XX:PermSize`/`-XX:MaxPermSize` for Java ≤ 7, and the **"PermGen (MiB)"** field is **hidden** unless the selected Java is ≤ 7. Default: 128 MiB (`DEFAULT_PERMGEN_MB`, the historical Prism/MultiMC value **[to be confirmed]**), minimum 64 MiB.
- **Metaspace** (Java 8+) needs no tuning. We expose no field; anyone who needs it uses `-XX:MaxMetaspaceSize` in the custom arguments.

### 3.3 GC presets

**"Garbage collector"** field (dropdown). Each preset is a list of flags, adapted by the launcher to the Java version and implementation before launching. **Implemented** (`hermes_core::instance::GcPreset` + `hermes_java::gc_flags`/`gc_flags_for`); the default preset is **G1**.

| Preset | Flags per Java version (as implemented) | Requirement | When to use |
|---|---|---|---|
| **G1 (Aikar adapted for the client)** — default | Java 8+: `-XX:+UseG1GC -XX:+ParallelRefProcEnabled -XX:MaxGCPauseMillis=200 -XX:+UnlockExperimentalVMOptions -XX:+DisableExplicitGC -XX:G1NewSizePercent=30 -XX:G1MaxNewSizePercent=40 -XX:G1HeapRegionSize=8M -XX:G1ReservePercent=20 -XX:G1HeapWastePercent=5 -XX:G1MixedGCCountTarget=4 -XX:InitiatingHeapOccupancyPercent=15 -XX:G1MixedGCLiveThresholdPercent=90 -XX:SurvivorRatio=32 -XX:+PerfDisableSharedMem -XX:MaxTenuringThreshold=1`. For `Xmx ≥ 12 GB`: `G1NewSizePercent=40`, `G1MaxNewSizePercent=50`, `G1HeapRegionSize=16M`, `G1ReservePercent=15`, `InitiatingHeapOccupancyPercent=20`. Java 7: only `-XX:+UseG1GC`. | HotSpot 7+ | General purpose; medium and large modpacks. With `Xmx > 12 GB` on Java 21+, a note suggests ZGC. |
| **Generational ZGC** | Java 21–22: `-XX:+UseZGC -XX:+ZGenerational`; Java 23+: `-XX:+UseZGC` (generational is the default, `ZGenerational` was deprecated in 23 and removed in 24 together with the non-generational mode); Java 15–20: `-XX:+UseZGC` (non-generational, with a note); Java < 15: falls back to G1 (with a note) | HotSpot 21+ (best) | Heaps ≥ 8 GB and machines with many cores. Sub-millisecond pauses, at the cost of extra CPU and memory. |
| **Shenandoah** | Java 25+: `-XX:+UseShenandoahGC -XX:ShenandoahGCMode=generational` (generational mode is a product feature since JDK 25); Java 12–24: `-XX:+UseShenandoahGC`; Java < 12: falls back to G1 (with a note) | OpenJDK builds with Shenandoah (Temurin, Microsoft and Zulu have it; **Oracle JDK does not**, which produces a note) | Low-pause alternative. Support is confirmed by the validator in §3.5. |
| **Custom** | no flags (only the additional JVM arguments) | — | Full control via custom arguments. Non-HotSpot JVMs (OpenJ9) always get no GC flags, whatever the preset, with a note. |

Reference, not shipped as a preset: the **official launcher's default arguments** are `-XX:+UnlockExperimentalVMOptions -XX:+UseG1GC -XX:G1NewSizePercent=20 -XX:G1ReservePercent=20 -XX:MaxGCPauseMillis=50 -XX:G1HeapRegionSize=32M` **[to be confirmed: the current list in the official launcher]**. Users who want them can pick Custom and paste them.

**Adaptations of Aikar's flags for the client** (the originals are for Paper servers; implemented in `g1_flags`):

- **`-XX:+AlwaysPreTouch` removed** on the client (see §3.4).
- **Removed** `-Dusing.aikars.flags=...` and `-Daikars.new.flags=true`, which are markers with no effect.
- **`-XX:G1RSetUpdatingPauseTimePercent=5`** was part of the original list, but may be obsolete in recent JDKs due to changes in G1 refinement **[to be confirmed: in which JDK]**. This is exactly the kind of flag the validator in §3.5 should catch. We do not include it in the preset.
- `-XX:+UnlockExperimentalVMOptions` must come before `G1NewSizePercent`/`G1MaxNewSizePercent` (experimental options).
- For heaps ≥ 12 GB, the preset scales automatically with `Xmx` using Aikar's large-heap values.

### 3.4 JIT, caches and memory pre-touch

| Option | Effect | Recommendation |
|---|---|---|
| `-XX:+AlwaysPreTouch` | Touches every heap page at startup. Eliminates page faults during play. | **Off by default.** Pros: fewer early stutters. Cons: slower startup (seconds with a high Xmx) and physical RAM committed from the start, which is bad on a desktop with a browser open. Only makes sense with `Xms = Xmx`. Expose as an advanced checkbox. |
| **CDS / AppCDS** | Archive of pre-processed classes, which reduces startup. JDK 12+ already ships a default CDS archive for JDK classes. `-XX:ArchiveClassesAtExit=app.jsa` (JDK 13+), `-XX:SharedArchiveFile=app.jsa`, `-XX:+AutoCreateSharedArchive` (JDK 19+). | **Out of the MVP.** Classes loaded by custom class loaders (Fabric/Knot, ModLauncher) have limited CDS support. The gain in modpacks is uncertain and the archive is invalidated when mods change. Investigate later **[to be confirmed: the real gain]**. |
| **AOT cache (Project Leyden)** | JDK 24 (JEP 483) and JDK 25 (JEP 514, `-XX:AOTCacheOutput`) **[to be confirmed: details]** | Future research for Java 25 instances (26.1+). |
| `-XX:ReservedCodeCacheSize=` | Size of the JIT code cache. The default with tiered compilation is ~240 MB **[to be confirmed]**. | Do not expose. Custom arguments only. Exhaustion sign: "CodeCache is full. Compiler has been disabled" in the log. We can detect it in the log and suggest an increase. |
| `-XX:+UseStringDeduplication` | Deduplicates Strings in G1 (8u20+). | Optional. Not included by default. |
| `-XX:+UseLargePages` / `-XX:+UseTransparentHugePages` | Large pages. | Do not expose. Requires OS configuration (Windows: the "Lock pages in memory" privilege, absent in the sandbox). |

### 3.5 Custom JVM arguments, sanitization and pre-validation

- Multi-line **"Additional JVM arguments"** text field, with shell-style tokenization (quotes and escapes), saved as a **list** of tokens, not a string.
- **Final command-line order** (proposal): `[wrapper] java [memory] [GC preset] [instance/group/global args] [mandatory launcher args: -Djava.library.path, -cp or -p, ...] mainClass [game args]`. User arguments come **before** the mandatory ones, so they do not accidentally override `-Djava.library.path` **[to be confirmed: with a duplicated property the last one wins; decide whether to allow deliberate overrides]**.
- **Sanitizer for untrusted sources (implemented: `sanitize_jvm_args`, rule R-JVMARGS in `02-sandbox.md` §6.4).** Arguments coming from modpacks, imports or other untrusted configs are filtered (case-insensitive) and each removal is reported with a typed, localized reason (`RemovedArg`):

  | Removed | Reason |
  |---|---|
  | `-XX:OnError…`, `-XX:OnOutOfMemoryError…` | Run OS commands |
  | `-javaagent…`, `-agentpath…`, `-agentlib…`, `-Xrun…` | Load arbitrary code |
  | `-Xbootclasspath…`, `--patch-module…` | Replace core Java classes |
  | `-Djava.ext.dirs`, `-Djava.endorsed.dirs`, `-Dsun.boot.library.path`, `-Dsun.boot.class.path` | Alter internal Java paths |
  | `@argfile`, `-XX:VMOptionsFile…`, `-XX:Flags=…` | Read more flags from a file, hiding them |
  | `-XX:+IgnoreUnrecognizedVMOptions` | Hides flag errors |
  | `-cp`, `-classpath`, `--class-path`, `-jar`, `-p`, `--module-path`, `--upgrade-module-path` (and their value), `--class-path=…`, `--module-path=…`, `--upgrade-module-path=…`, `-Djava.class.path=…` | The classpath belongs to the launcher |
  | `-Djava.library.path`, `-Djna.library.path`, `-Djna.boot.library.path`, `-Dorg.lwjgl.librarypath` pointing **outside the instance folder** | Native libraries from outside the instance |

  The launcher adds its own agent (the sandbox shim, `02-sandbox.md` §5.2) after sanitization.
- **Conflict detection** (implemented: `find_conflicts`): `-Xmx`/`-Xms` in the free-form arguments while the memory field is active (warning: "use the Memory field"); two collectors at once (`UseG1GC` + `UseZGC`); and collector flags alongside an active GC preset. User-typed arguments go through the same sanitizer when they come from an import.
- **Validation against the real Java, before launching (implemented: `validate_jvm_args`):**
  ```
  java <all final JVM flags> -version
  ```
  With a **10 s timeout**. Arguments that do not start with `-` are rejected up front (they would be taken as the main class). The output is parsed (`parse_jvm_errors`) for `Unrecognized VM option`, `Unrecognized option`, `Improperly specified VM option`, `must be enabled via -XX:+UnlockExperimentalVMOptions`/`UnlockDiagnosticVMOptions`, invalid heap sizes, initial heap above maximum, multiple/conflicting collectors, "not supported" options (errors) and `Ignoring option …; support was removed` / `… was deprecated` (warnings). If the JVM fails without a specific flag being identified, a generic "JVM failed" error carries the first meaningful output line. The UI shows the offending flag with the actions "Remove flag" and "Launch anyway".
  - The result is cached by `(hash of the flags, Java fingerprint)`. In practice, validation only runs when something changes.
  - Cost: ~100–300 ms. `-version` opens no window and does not load the game.
  - To autocomplete or document flags, `java -XX:+UnlockDiagnosticVMOptions -XX:+UnlockExperimentalVMOptions -XX:+PrintFlagsFinal -version` lists every `-XX` flag known to that Java, with type and value. Useful for UI suggestions.
- **Variables that inject hidden flags:** `JAVA_TOOL_OPTIONS`, `_JAVA_OPTIONS` and `JDK_JAVA_OPTIONS` (the last one only affects the Java 9+ `java` launcher). Remove them from the environment by default (already done for probing and validation). Prism removes `JAVA_HOME`, `JRE_HOME`, `CLASSPATH` and similar. If the user sets them explicitly in the instance's variables, they are honored.

### 3.6 Game arguments

- **"Additional game arguments"** field, appended at the end. Rarely used (e.g. `--demo`, mod flags).
- Block or warn about arguments the launcher already generates: `--username`, `--uuid`, `--accessToken`, `--gameDir`, `--assetsDir`, `--version`. Otherwise the directory sandbox could be bypassed.

### 3.7 Window

| Field | Default | Implementation |
|---|---|---|
| Width × Height | 854 × 480 (game default) | `--width`/`--height`. In 1.13+ versions, only when the `has_custom_resolution` feature is true in the `arguments.game` rules. In old ones (`minecraftArguments`), Prism appends `--width/--height` directly **[to be confirmed for alpha/beta]**. |
| Start maximized | off | There is no vanilla argument. Prism uses a trick with `options.txt`/a *launcher wrapper* **[to be confirmed: the mechanism]**. Evaluate whether it is worth it. |
| Fullscreen | off | Write `fullscreen:true` to `options.txt` before launching (only with the game closed). There is also `--fullscreen` in old versions **[to be confirmed]**. |
| Close/minimize the launcher when the game starts | "keep open" | Options: keep, minimize, close and reopen on exit. |
| Show console/log on start | off; open automatically on crash | — |

### 3.8 Environment variables

- Per-instance key/value editor (inherits from the group and global; see §4).
- The launcher **removes by default**: `JAVA_HOME`, `JRE_HOME`, `CLASSPATH`, `JAVA_TOOL_OPTIONS`, `_JAVA_OPTIONS` and `JDK_JAVA_OPTIONS` (§3.5). In sandboxed launches on Windows the environment block is built **only** from the launch plan, and must contain `LOCALAPPDATA` (`02-sandbox.md` §2.7).
- The launcher **sets** variables for custom commands (§3.9), along the lines of Prism (`$INST_NAME`, `$INST_ID`, `$INST_DIR`, `$INST_MC_DIR`, `$INST_JAVA`, `$INST_JAVA_ARGS`). Our proposal: `HERMES_INST_NAME`, `HERMES_INST_ID`, `HERMES_INST_DIR`, `HERMES_INST_MC_DIR`, `HERMES_INST_JAVA`, `HERMES_INST_JAVA_ARGS`, `HERMES_LAUNCHER_DIR`, plus the `INST_*` names for compatibility with Prism scripts.

### 3.9 Pre-launch, wrapper and post-exit commands

| Field | Semantics |
|---|---|
| **Pre-launch** | Runs before Java. An exit code ≠ 0 **aborts** the launch (Prism's behavior). Configurable timeout (default: none, with a cancel button). |
| **Wrapper** | Prefix for the Java command, e.g. `gamemoderun`, `mangohud`, `prime-run` or `firejail ...`. The final command becomes `wrapper... java ...`. |
| **Post-exit** | Runs after the game process ends, with `HERMES_EXIT_CODE` available **[proposal]**. |

**Interaction with the sandbox:**

- **Default:** all three commands run **inside the instance sandbox**, with the same filesystem and network restrictions. That makes sense: the typical command (syncing mods, backing up `saves/`) works on the instance's files, and an imported modpack must not gain unrestricted execution via `instance.toml`.
- The **wrapper** is inside the sandbox by definition, since it is what runs Java: `sandbox → wrapper → java`. Tools such as `gamemoderun` and `mangohud` need access to host libraries and sockets (GameMode's D-Bus, for example). The sandbox profile must allow those paths, or the wrapper fails silently **[to be detailed in the sandbox document]**. On Windows, note that the Job's one-process limit and the child-process policy make wrappers that spawn Java as a child impossible without relaxing them.
- **Commands coming from imports** (mrpack/CurseForge/Prism) are **never** applied automatically. The user must review and approve them.
- Advanced per-instance option **"Run commands outside the sandbox"**, with an explicit warning and confirmation.
- The shell is `cmd /C` on Windows and `sh -c` on Unix. Document the quoting difference.

### 3.10 Dedicated GPU (hybrid laptops)

| OS | Mechanism | Proposal |
|---|---|---|
| **Windows 10/11** | Per-executable GPU preference in `HKCU\Software\Microsoft\DirectX\UserGpuPreferences`: a value named after the full `.exe` path with data `GpuPreference=2;` (high performance). It is what *Settings → System → Display → Graphics* does. The `NvOptimusEnablement`/`AmdPowerXpressRequestHighPerformance` exports only work on the main executable. Since the process is `javaw.exe`, they do not apply. | **"Prefer dedicated GPU"** checkbox, which writes the preference for the instance runtime's `javaw.exe`. Side effect: it applies to **every** use of that `javaw.exe`. With managed runtimes (exclusive to Hermes), that is acceptable. NVIDIA drivers also consult their own profiles **[to be confirmed: precedence]**. |
| **Linux (Mesa, PRIME)** | `DRI_PRIME=1` | "Use dedicated GPU" checkbox, which sets the environment variables (Prism does the same). |
| **Linux (proprietary NVIDIA)** | `__NV_PRIME_RENDER_OFFLOAD=1`, `__VK_LAYER_NV_optimus=NVIDIA_only`, `__GLX_VENDOR_LIBRARY_NAME=nvidia` | Same checkbox; detect the NVIDIA driver and set all three. |
| **macOS** | The system chooses by itself (Intel Macs with a dGPU). | Do not expose. |

On Linux, also expose (like Prism) **"Use GameMode"** (`gamemoderun` wrapper) and **"Use MangoHud"**, both off and only shown if the binary exists.

---

## 4. Settings inheritance

### 4.1 Levels

```
Global  →  Group (optional)  →  Instance
```

- Each **section** (not each field) has an **"Override"** checkbox on the group and on the instance. When unchecked, the section shows the inherited values read-only, with their origin indicated ("inherited from group *Modpacks*").
- This is Prism's model (`OverrideJavaLocation`, `OverrideMemory`, `OverrideJavaArgs`, `OverrideWindow`, `OverrideCommands`, `OverrideConsole` ...), plus the **Group** level. Prism does not inherit settings by group; for it, groups are only organizational **[to be confirmed in Prism 9/10]**.
- *Current implementation:* `hermes_core::instance::JavaSettings` uses `Option` fields meaning "inherit from the global settings" (**Global → Instance**). Groups exist in `hermes-instance` (`Groups`), but only for organization; group-level inheritance is still an open decision (§10).

### 4.2 Sections

| Section | Fields |
|---|---|
| Java (installation) | Java (Automatic/path), skip compatibility check, download automatically |
| Memory | Xms, Xmx, PermGen (conditional), AlwaysPreTouch |
| JVM arguments | GC preset, additional arguments |
| Game | game arguments |
| Window | resolution, maximized, fullscreen, launcher behavior, console |
| Environment | variables (see merge below) |
| Commands | pre, wrapper, post, run outside the sandbox |
| Performance/GPU | dedicated GPU, GameMode, MangoHud |

### 4.3 Merge rules

- **Scalar values:** the most specific level with "Override" on wins.
- **Additional JVM arguments:** "Replace" mode (default) or "Append to inherited". The latter allows, for example, a global `-Dfile.encoding=UTF-8` and an instance with one extra flag.
- **Environment variables:** merged by key. An explicit empty value **removes** the inherited variable.
- **Persistence:** `instance.toml` only stores the overridden sections, so changing the global settings affects every instance that inherits them.

---

# PART B — Instances

**Implemented** in `crates/hermes-instance`: instance repository and groups (`instance.toml`, schema migrations with `.bak-v<n>` backups), play time, content scanning (mods/resource packs/shader packs), `servers.dat`, server list ping, `options.txt` keybinds, icon library and the resource pack scanner. Every write that the running game could clobber is refused while the instance runs (`InstanceLock`/`is_running`).

## 5. Creation

### 5.1 "New instance" dialog fields

| Field | Details |
|---|---|
| Name | Required and unique (case-insensitive). Also generates the folder name, sanitized: no `<>:"/\|?*`, no Windows reserved names (`CON`, `NUL`...), no trailing dot or space. |
| Icon | Icon picker (§5.4): built-in library, modpack icons saved automatically, user icons and "Choose file…". |
| Group | Editable combo (creates a new group). |
| Game version | List from `version_manifest_v2.json`. Filters: **Release**, **Snapshot**, **Beta** (`old_beta`), **Alpha** (`old_alpha`), **Experimental**. Text search and sorting by `releaseTime`. |
| Mod loader | None / Fabric / Quilt / Forge / NeoForge. Show only those supporting the chosen version. |
| Loader version | List from the loader's meta, with the "recommended" one preselected (latest stable). |

Notes:

- **"Experimental":** the manifest only has `release`, `snapshot`, `old_beta` and `old_alpha`. April Fools' snapshots appear as `snapshot`. Experimental versions such as the *Combat Tests* and the 1.18 *experimental snapshots* **are not in the manifest** and would require a separate source, such as Prism's meta **[to be confirmed: Prism meta's coverage]**. Proposal: the "Experimental" filter is disabled in the MVP.
- Loader endpoints (details in `03-integrations.md` §4):
  - Fabric: `https://meta.fabricmc.net/v2/versions/loader/{mc}`
  - Quilt: `https://meta.quiltmc.org/v3/versions/loader/{mc}`
  - Forge: `https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml` + `promotions_slim.json`
  - NeoForge: `https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge`
- At creation we already resolve the Java requirement (§2) and warn if no compatible Java is available, offering a download.

### 5.2 Import

| Format | Identification | Relevant content |
|---|---|---|
| **Modrinth `.mrpack`** | zip with `modrinth.index.json` | `dependencies` (`minecraft`, `fabric-loader`, `quilt-loader`, `forge`, `neoforge`); `files[]` with `path`, `hashes` (sha1/sha512), `downloads[]`, `env.client`; `overrides/` and `client-overrides/` folders (the latter wins on the client). Download domains are restricted to an allowlist (`03-integrations.md` §5.1.4). |
| **CurseForge zip** | zip with `manifest.json` (`manifestType: "minecraftModpack"`) | `minecraft.version`, `minecraft.modLoaders[{id: "forge-47.2.0", primary}]`, `files[{projectID, fileID, required}]`, `overrides` (folder name). Downloads require the CurseForge API (key), and some files have distribution blocked. In that case, guide the manual download, as Prism does. |
| **Prism/MultiMC zip** | `instance.cfg` + `mmc-pack.json` | Convert compatible components and settings. **Do not** import custom commands without approval (§3.9). JVM arguments go through the sanitizer (§3.5). |
| **Loose `.minecraft` folder** | — | Import as a "vanilla + mods" instance, trying to infer the version. |

Security validations on import (implemented in `hermes-platforms`' pack parsers): reject zip entries with `..`, absolute paths, drive letters/`:` or Windows reserved names (*zip slip*), limit the total uncompressed size and verify declared hashes.

### 5.3 Copying an instance

- Dialog: new name, group, and checkboxes **"Copy worlds"**, **"Copy screenshots"**, **"Copy logs/crash reports"** (off), **"Copy accounts/servers"** (`servers.dat`, on), **"Copy options.txt"** (on) and **"Keep play time history"** (off) (implemented: `DuplicateOptions`).
- Use *reflinks* or *hardlinks* when the filesystem supports them (ReFS/Btrfs/APFS clonefile), falling back to a regular copy. Do not hardlink worlds, which are mutable.
- Play time starts from zero on the copy (§9.1).

### 5.4 Instance icons

**Where the user changes it:** on the pencil badge over the instance header art, in "Change" in the new instance dialog, in the instance's Settings → General and in the card's context menu ("Change icon…"). All four open the same picker (screen 15 of the prototype).

**Picker:**

- **Preview** in three real sizes: header (128), card (52) and list/rail (20–32).
- **Tabs:** All · Default · Modpacks · My icons, with search by name.
- **"Choose file…"** opens the system's native file picker (on Windows, `IFileOpenDialog` via `rfd`) filtered to PNG/JPG/WebP/GIF. Drag and drop onto the picker or the card is also accepted. Non-square images are center-cropped (an interactive crop with drag and zoom is a possible later addition).
- **"Restore modpack icon"** appears when the instance came from a modpack.

**On-disk icon library** (`<data>/icons/`, implemented: `IconLibrary`):

| Folder | Origin | Rules |
|---|---|---|
| `builtin/` | Bundled with Hermes (own art: pixel-art blocks and symbols) | Read-only, updated with the app. |
| `packs/` | **Saved automatically** when installing or updating a modpack | Named `<platform>-<projectId>.png`. Updated if the project icon changes. Never deleted while an instance uses it. |
| `custom/` | Chosen by the user | Named by the SHA-256 of the content (deduplication), with the original name kept as metadata (sidecar). "Manage folder" opens it in the file explorer. |

The instance references the icon by key (`icon = "packs/modrinth-5FFgwNNP"`, also `builtin/<name>` and `custom/<sha256>`) in `instance.toml`, never by absolute path. That way, exporting or importing the instance carries the icon in the zip.

**Reinstall (Technic and FTB instances).** Downloads the installed version again into `.hermes/reinstall/staging` and applies it journaled (`hermes_instance::modpack::plan_reinstall`): mods, shaders, resource packs and `bin/` are restored; worlds, options, configs and the server list are kept (other pack files are only added when missing). A second file of a pack mod (same mod id) is removed and copied to `.hermes/backups/reinstall-<time>/`. A Solder build that is no longer listed is an error; packs without Solder get the currently published zip.

**Icon origin per platform** (implemented in `hermes_platforms::icons`; details in `03-integrations.md`): Modrinth: the project's `icon_url`; CurseForge: the mod's `logo.thumbnailUrl` / `logo.url`; Technic: `logo`/`icon` from the modpack API; FTB: the pack's "square" art. `.mrpack` and CurseForge zips imported from a file carry no guaranteed icon, so the launcher tries via hash and project and, failing that, uses the default **[to be confirmed: exact fields of each API]**.

**Safe processing (implemented):** images are untrusted input, and the Minecraft2Shell case shows media parsers are attack surface. Therefore:

- Decoding happens in the launcher, with the `image` crate (pure Rust, no native libpng/libjpeg) and with limits: at most **4 MB** of file and **4096×4096** declared pixels, checked **before** decoding. GIF uses only the first frame.
- The result is always **re-encoded** as a metadata-free **256×256 PNG** (center-cropped to a square). The original file is never kept nor displayed.
- SVG and ICO are left out of the MVP, because SVG is a complex format (scripts, external references) and adds no value here.

---

## 6. Content management

### 6.1 Mods — reading metadata

Detection order inside the jar/zip (there may be more than one, as in multi-loader jars):

| File | Loader | Fields we use |
|---|---|---|
| `fabric.mod.json` | Fabric (and Quilt, for compatibility) | `id`, `version`, `name`, `description`, `authors[]` (string or `{name}`), `icon` (string or size→path map), `depends`/`recommends`/`suggests`/`breaks`/`conflicts`, `environment`, `jars[]` (jar-in-jar), `contact.homepage/sources/issues` |
| `quilt.mod.json` | Quilt | `quilt_loader.id`, `quilt_loader.version`, `quilt_loader.metadata.{name, description, contributors, icon, contact}`, `quilt_loader.depends[]` (string or object with `id`, `versions`, `optional`) |
| `META-INF/mods.toml` | Forge (1.13+) and NeoForge < 20.5 | `[[mods]]`: `modId`, `version`, `displayName`, `description`, `logoFile`, `authors`, `displayURL`. `[[dependencies.<modId>]]`: `modId`, `mandatory` (Forge) or `type` (NeoForge), `versionRange`, `side`. When `version = "${file.jarVersion}"`, read `Implementation-Version` from `META-INF/MANIFEST.MF`. |
| `META-INF/neoforge.mods.toml` | NeoForge (MC 1.20.5+) | Same structure. Dependencies use `type = "required"\|"optional"\|"incompatible"\|"discouraged"` **[to be confirmed: the full list]** |
| `mcmod.info` | Forge ≤ 1.12.2 | JSON: an array of mods **or** `{ "modListVersion": 2, "modList": [...] }`. Fields `modid`, `name`, `version`, `mcversion`, `description`, `authorList`, `logoFile`, `url`, `dependencies`. The JSON is often malformed (trailing commas, line breaks in strings), so the parser must be tolerant. |
| `litemod.json` / `riftmod.json` | LiteLoader / Rift (legacy) | Name and version only **[low priority]** |

Other details:

- **Icon:** extract from the declared path, cache by file hash in `<data>/cache/mod-icons/` and resize to 64 px (same decoding limits as §5.4).
- **Metadata cache:** key `(name, size, mtime)`. Opening hundreds of jars every time the tab opens is slow.
- **Remote identification (for updates):** Modrinth via the file's `sha1`/`sha512` (`POST /v2/version_files`). CurseForge via the file's **MurmurHash2 fingerprint** (seed 1) without the whitespace bytes (`0x09, 0x0A, 0x0D, 0x20`) and `POST /v1/fingerprints/432` (implemented in `hermes_platforms::hashes`; see `03-integrations.md` §5.2.2).

### 6.2 Mods — operations

| Operation | Implementation |
|---|---|
| Enable/disable | Rename `X.jar` ↔ `X.jar.disabled`, like Prism. Loaders ignore files not ending in `.jar`. Handle the conflict where both `X.jar` and `X.jar.disabled` exist. |
| Remove | Move to the OS trash (default) or `<instance>/.hermes/trash/` (implemented: `Trash`). Never delete directly. |
| Update / switch version | Query the source provider (recorded in `.hermes/content.json`, or discovered via hash). Filter by game version and loader. Download to a temporary location and swap atomically. Keep the previous version for "undo". |
| View dependencies | Graph from the metadata. Flag **missing** dependencies (required with no matching mod), **incompatible** (`breaks`/`incompatible`) and **optional** ones. Ignore IDs provided by the loader itself (`minecraft`, `java`, `fabricloader`, `forge`, `neoforge`, `quilt_loader`). |
| Open folder / drag and drop | Copy into `mods/`, detect duplicates by `modId` and offer replacement. |

Write operations on the mods folder are **blocked while the instance runs**: on Windows the jar is locked, and on any OS swapping the file under the JVM is risky.

### 6.3 Other content

| Type | Folder | Notes |
|---|---|---|
| Resource packs | `resourcepacks/` (`texturepacks/` before 1.6.1) | Read `pack.mcmeta` (`pack.pack_format`, `description`, which can be JSON text/component) and `pack.png`. Real enabling is in `options.txt` (`resourcePacks:[...]`). Recommendation: the launcher only **installs/removes**; order and activation stay in the game. **Every pack goes through the resource pack scanner** (below) before launch. |
| Shader packs | `shaderpacks/` | Requires Iris (Fabric/Quilt/NeoForge) or OptiFine. The tab shows a warning if neither is installed. Packs are a zip or a folder with `shaders/`. |
| Data packs | `saves/<world>/datapacks/` | Per world. The tab lists worlds → data packs. Read `pack.mcmeta`. |
| Worlds | `saves/<world>/` | Read `level.dat` (**gzip-compressed** NBT): `LevelName`, `LastPlayed`, `GameType`, `Version.Name`. Icon: `icon.png`. Actions: **backup** (zip in `<instance>/.hermes/backups/` with N-rotation), **export** (zip), **duplicate**, **remove** (trash). Backup only with the instance closed, or with a warning about inconsistency. |
| Screenshots | `screenshots/` | Gallery with thumbnails; copy to the clipboard; open folder. |
| Logs | `logs/latest.log`, `logs/*.log.gz`, `logs/debug.log` | Viewer with search and level highlighting. Read `.gz` on the fly. |
| Crash reports | `crash-reports/crash-*.txt` and `hs_err_pid*.log` (JVM crash, at the root of the game directory) | Highlight "Description" and the suspected-mods section. "Copy for support" button. Uploading to a paste service is still to be decided (§10). |

**Resource pack scanner (implemented, initial version: `hermes_instance::scanner`; design in `02-sandbox.md` §6.7).** Static inspection only (zip directory + small headers); nothing is decoded by native parsers. Findings are typed with a severity and localized (`instance-scan-*` Fluent ids):

| Finding | Severity |
|---|---|
| Entry with `..`, an absolute path or a drive letter (path traversal) | Critical |
| Executable/native code by extension or magic bytes | High |
| TTF/OTF/TTC/OTC/WOFF/WOFF2 font (parsed by FreeType natively) | Info |
| Font with anomalous size (> 16 MiB or < 12 bytes) or wrong magic | High |
| `font/*.json` provider referencing a TTF font | Info |
| Core shader override (`assets/minecraft/shaders/core`) | Warning |
| Single entry larger than 128 MiB | Warning |
| Suspicious compression ratio (> 200:1 on entries above 10 MiB) or total size (> 2 GiB) — zip bomb | High |
| More than 100,000 entries | High |
| Archive cannot be read | Warning |

---

## 7. Servers

### 7.1 `servers.dat` format

- **Uncompressed NBT** (confirmed on minecraft.wiki). Root: a compound with `servers` (a list of compounds).
- Fields of each server:

| Field | Type | Meaning |
|---|---|---|
| `name` | String | Display name |
| `ip` | String | Address (`host`, `host:port`, IPv6 in brackets) |
| `icon` | String | 64×64 PNG in **Base64, without the** `data:image/png;base64,` **prefix** |
| `acceptTextures` | Byte (0/1) | Server resource pack. **Absent = prompt**, 1 = always accept, 0 = never (implemented: `TexturePolicy::{Prompt, Enabled, Disabled}`) |
| `hidden` | Byte (0/1) | Hidden from the Multiplayer list (added in 1.19 pre1) |
| `acceptedCodeOfConduct` | Int | Hash of the accepted code of conduct; absent if none (added in 1.21.9 / 25w34a) |

- History: `hideAddress` existed from 12w42a to 1.7.6 (removed); `icon` since 13w41a; `acceptTextures` since 1.7.6-pre1.
- The game does **not** store "Direct Connection" there (it lives in `options.txt` as `lastServer`) nor LAN servers.
- The game keeps a `servers.dat_old` as a backup when saving **[to be confirmed]**.

### 7.2 Launcher operations

**Implemented** in `hermes_instance::servers` (`ServerList`, `ServerEntry`):

- **Add / edit / remove / reorder.** The NBT list order is the order shown in the game.
- **Preserve unknown fields:** the whole NBT tree is kept (own NBT reader/writer, `hermes_instance::nbt`) and each `ServerEntry` wraps its compound, so `acceptedCodeOfConduct` and future fields survive the round trip.
- **Safe writes:** only with the instance **closed** (the game rewrites the file when the list changes and when it refreshes icons); refused while the game runs. Backup to `servers.dat.hermes-bak`, then an atomic write (temp file → `fsync` → rename). Files larger than 32 MiB are refused (real ones are a few KB plus icons).
- When copying the instance, offer to copy `servers.dat` (§5.3). Future: an optional "global" server list synchronized between instances.
- The per-version vulnerability feed can switch `acceptTextures` to Disabled for affected versions (`02-sandbox.md` §6.7).

### 7.3 Status ping

**Implemented** in `hermes_instance::ping` (default port 25565, default timeout 5 s, 2 MiB packet cap, pluggable SRV resolver).

**Modern protocol (1.7+):**

1. Resolve the `_minecraft._tcp.<host>` SRV record when the port is not explicit. SRV is a full redirect: the handshake uses the target's host and port.
2. Handshake (packet `0x00`): `protocol version` (VarInt; **-1** by convention when only pinging), `server address` (String), `port` (u16), `next state = 1`.
3. Status Request (`0x00`, empty) → Status Response (`0x00`, JSON): `version.{name, protocol}`, `players.{max, online, sample[]}`, `description` (text component), `favicon` (64×64 PNG data URI), `enforcesSecureChat`.
4. Ping Request (`0x01`, Long) → Pong (`0x01`, same Long). Latency is measured here.
5. If the JSON is invalid, fall back to legacy.

**Legacy protocol (pre-1.7):**

| Server versions | Request | Response |
|---|---|---|
| 1.6 | `FE 01 FA` + `MC|PingHost` plugin message (protocol, host, port) | `0xFF` (kick) with a UTF-16BE string: `§1\0<protocol>\0<version>\0<MOTD>\0<online>\0<max>` **[to be confirmed: the NUL separator in this variant]** |
| 1.4–1.5 | `FE 01` | same format as 1.6 |
| Beta 1.8–1.3 | `FE` | `0xFF` with `MOTD§online§max` |

Strategy: try the modern protocol first, falling back to legacy on error, with a total timeout of ~5 s per server. Pings run **outside the game sandbox** (in the launcher process), with limited concurrency (e.g. 8 simultaneous).

Display: MOTD with formatting (`§` codes and JSON components), player count, version, latency and icon. Warn when `version.protocol` does not match the instance's protocol. The version → protocol table comes from external data **[source to be defined]**.

Updating the `icon` in `servers.dat` with the fetched favicon is optional and only with the game closed.

### 7.4 "Join server directly"

| Version | Mechanism |
|---|---|
| **1.20+ (23w14a)** | `--quickPlayMultiplayer <address>`. Also `--quickPlaySingleplayer <world folder>`, `--quickPlayRealms <id>` and `--quickPlayPath <log file>`. In `arguments.game`, these arguments are conditioned on the `has_quick_plays_support`, `is_quick_play_singleplayer`, `is_quick_play_multiplayer` and `is_quick_play_realms` features. Enabling the feature is enough, and the JSON template inserts the argument. |
| **< 1.20** | `--server <host> --port <port>`, appended manually to the game arguments, as Prism does. Supported since ~1.6 **[to be confirmed: exact range and whether they still work in 1.20+]**. |
| **Applet/legacy (pre-1.6)** | Applet `server`/`port` parameters **[to be confirmed; low priority]** |

With `--server`, the client does not resolve SRV in some old versions **[to be confirmed]**. That is why the launcher resolves the SRV first and passes the final host and port.

UI: a "Play on this server" button in the Servers tab, an "Auto-join" option in the instance settings, and a desktop shortcut with a server.

---

## 8. Controls (keybinds)

**Implemented** in `hermes_instance::keys` (codec, modifiers, vanilla catalog, conflict detection) and `hermes_instance::options` (`OptionsFile`, `PendingOptions`).

### 8.1 Vanilla storage

`options.txt` lives in the instance's game directory. The format is one `name:value` line per option; the separator is the **first** `:`. Keybinds use the `key_` prefix + the action ID.

**1.13+ format (since 17w43a, the LWJGL 2 → 3 migration):**

```
key_key.forward:key.keyboard.w
key_key.attack:key.mouse.left
key_key.pickItem:key.mouse.middle
key_key.smoothCamera:key.keyboard.unknown
```

- Keyboard: `key.keyboard.<name>` (`left.shift`, `keypad.0`, `grave.accent`, `f3`...). The `key.keyboard.` prefix came in 17w45a.
- Mouse: `key.mouse.left|right|middle` and `key.mouse.4`, `key.mouse.5`...
- Unbound: `key.keyboard.unknown` since 17w49a (before: `key.keyboard.-1`).
- In 26.3 Snapshot 4, valid but unnamed codes changed from `scancode.###` to `key.keyboard.###`. The wiki also mentions key mapping changes via SDL in 26.4 **[to be confirmed: impact on the format]**.

**Pre-1.13 format (LWJGL 2):**

```
key_key.forward:17      (W)
key_key.jump:57         (Space)
key_key.sneak:42        (Left Shift)
key_key.attack:-100     (left button)
key_key.use:-99         (right button)
key_key.pickItem:-98    (middle button)
```

- Keyboard: `org.lwjgl.input.Keyboard` codes (DirectInput-style scancodes; `0` = unbound).
- Mouse: `button − 100` (left −100, right −99, middle −98, button 4 = −97...). Mouse binding in Java arrived in 1.8-pre **[to be confirmed; minecraft.wiki mentions "negative numbers" without listing the values]**.
- Old versions (early alpha/beta) used names such as `key_Forward`, `key_Jump`, renamed to `key_key.forward` etc. **[to be confirmed: exact rename version]**.

**Modifiers:**

- Vanilla has **no** modifiers (combinations) for keybinds.
- **Forge and NeoForge** add `KeyModifier` (`NONE`, `SHIFT`, `CONTROL`, `ALT`). The value is written as `<key>:<MODIFIER>` when the modifier is not `NONE`. Resulting line:
  ```
  key_key.inventory:key.keyboard.e:SHIFT
  ```
  Confirmed in NeoForge's patch (`Options.java.patch`, 1.21.x branch): it writes `saveString() + ":" + getKeyModifier()` and, when reading, does `split(":")` with `[0]` = key and `[1]` = modifier. The `CONTROL` spelling comes from Forge's API. For Forge (not NeoForge) we assume the same format **[to be confirmed in Forge's code]**.
- **Fabric** has no native modifiers. Mods such as Amecs add their own, possibly in a separate file **[to be confirmed]**.

### 8.2 Vanilla keybinds and when they appeared

Source: minecraft.wiki, *Options.txt (Java Edition)*. Defaults are in the 1.13+ format.

| ID (`key_...`) | Default | Since | Notes |
|---|---|---|---|
| `key.forward` / `left` / `back` / `right` | W / A / S / D | b1.0 | formerly `key_Forward` etc. |
| `key.jump` | space | b1.0 | |
| `key.sneak` | left.shift | b1.0 | |
| `key.drop` | q | b1.0 | |
| `key.inventory` | e | b1.0 | |
| `key.chat` | t | b1.0 | |
| `key.attack` | mouse.left | b1.8 | |
| `key.use` | mouse.right | b1.8 | formerly `key_Build` |
| `key.playerlist` | tab | b1.8 | |
| `key.pickItem` | mouse.middle | b1.8 | |
| `key.fog` | — | b1.0 | **removed** in b1.8 |
| `key.command` | slash | 1.3.1 | |
| `key.sprint` | left.control | 1.7.2 | |
| `key.screenshot` | f2 | 1.7.2 | |
| `key.togglePerspective` | f5 | 1.7.2 | |
| `key.smoothCamera` | (unbound) | 1.7.2 | |
| `key.hotbar.1` … `key.hotbar.9` | 1 … 9 | 1.7.2 | |
| `key.fullscreen` | f11 | 1.7.4 | |
| `key.streamStartStop`, `streamPauseUnpause`, `streamCommercial`, `streamToggleMic` | — | 1.7.x | **removed** in 15w31a (1.9) |
| `key.spectatorOutlines` | (unbound) | 1.8 | |
| `key.swapHands` → `key.swapOffhand` | f | 1.9 → renamed in 1.16 | offhand action |
| `key.saveToolbarActivator` | c | 1.12 | creative |
| `key.loadToolbarActivator` | x | 1.12 | creative |
| `key.advancements` | l | 1.12 | |
| `key.socialInteractions` | p | 1.16.4 | replaced by `key.otherPlayers` in 26.4 (snapshot) |
| `key.quickActions` | g | 1.21.6 | |
| `key.spectatorHotbar` | mouse.middle | 1.21.9 | |
| `key.toggleGui` | f1 | 1.21.11 | previously hard-coded |
| `key.toggleSpectatorShaderEffects` | f4 | 1.21.11 | |
| `key.debug.overlay`, `key.debug.modifier` and about 20 `key.debug.*` | f3 + letters | 1.21.11 | e.g. `key.debug.reloadChunk` (a), `showHitboxes` (b), `showChunkBorders` (g), `copyLocation` (c) |
| `key.friends` | o | 26.2 | |
| `key.otherPlayers` | p | 26.4 (snapshot) | |
| `key.repeatRecipeOrTrade` | r | 26.4 (snapshot) | |

There are also April Fools' keybinds (`key.potato`, `key.boss_mode`, `key.decrease_view`, `key.increase_view`). They only appear in the joke versions.

### 8.3 Data model (mapping by version range)

Game versions do not follow semver (`1.21.11`, `26.1`, `24w14a`, `b1.8`). That is why ranges use the **manifest order** (`releaseTime`), not string comparison. For 1.9+ versions the **DataVersion** can be used if available, but `releaseTime` covers them all.

```rust
/// Embedded catalog (versioned TOML/JSON in the Hermes repository)
struct KeyActionDef {
    id: &'static str,                 // "key.swapOffhand"
    category: &'static str,           // "key.categories.inventory"
    ranges: Vec<KeyActionRange>,      // ID, default and format may change over time
}
struct KeyActionRange {
    since: VersionRef,                // e.g. "1.16" (manifest version id)
    until: Option<VersionRef>,        // exclusive; None = current
    storage_id: &'static str,         // "key.swapHands" in the 1.9..1.16 range
    default: KeyRef,                  // default key in that range
}

enum KeyRef {
    Unbound,
    Keyboard(KeyName),                // canonical (GLFW-style) name: "w", "left.shift"
    Mouse(u8),                        // 0=left, 1=right, 2=middle, 3.. extras
    RawCode(i32),                     // numeric LWJGL 2 code without a known name (kept verbatim)
}

enum KeyCodec { Lwjgl2Numeric, Named /* 17w43a+ */ }

struct Binding {
    action: String,                   // effective storage_id
    key: KeyRef,
    modifier: Option<Modifier>,       // Forge/NeoForge only
    origin: BindingOrigin,            // Vanilla | Mod { mod_id } | Unknown
}
```

- **`KeyCodec`** converts `KeyRef` ↔ `options.txt` text. `Lwjgl2Numeric` needs an LWJGL2 → canonical name table (≈ 130 entries, built from the public `org.lwjgl.input.Keyboard` constant values) and the `−100 + button` rule for the mouse. Unknown numeric codes are preserved as `RawCode`. The codec of an existing file is detected from its content (`OptionsFile::detect_codec`).
- **Codec boundary:** 17w43a. Versions between 17w43a and 17w49a have transitional spellings (`key.keyboard.-1`, names without the prefix). Proposal: **read-only support** for those, writes only for releases **[open decision]**. A third codec for 26.3-snap4+ spellings will be added only if needed.
- The catalog is **data**, not code. It can be updated without recompiling the launcher (downloaded along with the metadata).

### 8.4 Conflict detection

- Conflict = two actions with the same `(key, modifier)` **in the same context**. Vanilla treats every keybind as global and marks any duplicate in red. Some duplicates are intentional and valid in vanilla itself:
  - `key.debug.overlay` and `key.debug.modifier` (both F3);
  - `key.spectatorHotbar` and `key.pickItem` (middle button, different contexts);
  - `key.debug.copyLocation` and `key.debug.crash` (C, combined with F3).
- Proposal (implemented in the catalog): a list of **tolerated pairs** and three alert levels: **conflict** (red), **tolerated conflict** (grey, with an explanation) and **conflict with a mod** (yellow, because Forge/NeoForge have `IN_GAME`/`GUI` contexts and it may not be a real conflict **[to be confirmed]**).
- Keys reserved by the OS (Win, Alt+Tab, Cmd+Q) produce an informational warning.

### 8.5 Writing `options.txt` safely

Implemented in `OptionsFile`:

1. **Only with the instance closed.** The game writes `options.txt` when options change and on exit, overwriting any external change. Saving is refused while the game runs; the UI blocks editing and shows "Close the game to edit".
2. **Read and preserve everything.** A line parser that keeps the order, unknown lines (mod options, mod `key_` lines, future options, comments, blank lines) and untouched values byte for byte. Only changed lines are re-rendered.
3. **Backup:** `options.txt.hermes-bak` (latest) and, optionally, rotation in `.hermes/backups/options/`.
4. **Atomic write:** temporary file → `fsync` → rename.
5. **Encoding:** UTF-8, no BOM; the **detected line ending** (LF or CRLF) and the trailing newline are preserved. Files over 4 MiB are refused.
6. **Refuses to save without `version`** (DataVersion): the game would discard such a file (§8.6).
7. **Mod files:** OptiFine's `optionsof.txt` and files in `config/` are not touched.

### 8.6 New instance without `options.txt`

The `version` (DataVersion) field is critical. According to minecraft.wiki, **if it is missing, the file is replaced with the defaults**. Generating a "partial" `options.txt` with only keybinds would make the game discard it. Two options:

- **(A) Apply after the first launch (recommended for the MVP; implemented).** The instance stores the desired keybinds (and optionally `lang`) in **`.hermes/pending-options.json`** (`PendingOptions`, bindings in the 1.13+ named form). On the first launch, the game creates `options.txt`. When the game exits, the launcher calls `PendingOptions::apply_if_ready`: if `options.txt` now has a `version`, the pending bindings are converted with the file's detected codec, written (with the usual backup and atomic write) and the pending file is deleted; if not, they are kept for the next exit. The effect therefore shows on the 2nd launch **[to be confirmed: UX; launching once in a "prepare" mode might be worse]**. The Controls screen shows "options.txt doesn't exist yet: changes will be applied after the first launch".
- **(B) Generate with the correct DataVersion.** Each version's DataVersion is in `version.json` inside the client jar (`world_version`) **[to be confirmed: field name]**. The launcher could extract it and generate `version:<n>` + keybinds + `lang`. The game then fills in the rest with defaults. For versions without a DataVersion (pre-15w32a), missing lines simply get the defaults **[to be confirmed: behavior in old versions]**.
- **Global options template:** the user defines "default keybinds and language for new instances" (converted by the version's codec). This is the main UX gain.

### 8.7 Mod keybinds (future)

- **Fabric** (via `KeyBindingHelper`), **Forge** and **NeoForge** register `KeyMapping`s that vanilla writes to the **same `options.txt`**, with `key_<id>`. Example: `key_key.journeymap.map_toggle_alt:key.keyboard.j`. In other words, the editor already sees them as "unknown lines with the `key_` prefix".
- **Attribution to a mod:** the ID prefix usually contains the modid, but that is a convention, not a rule. Better to scan the jars and look for the translation key in the language files.
- **Readable names:** language files inside the jar, `assets/<modid>/lang/<locale>.json` (1.13+) or `.lang` in `key=value` format (pre-1.13, with locale `en_US`). Fallback: `en_us`, then the ID itself. Category: the category translation key (`key.categories.*` or the mod's).
- **Vanilla names:** `assets/minecraft/lang/en_us.json` is inside the client jar; the other languages come from the asset index (`minecraft/lang/pt_br.json`).
- **Mod defaults** are not in `options.txt` until the first save, and we cannot know the default without running the mod. Show "unknown default" and do not offer "restore default" for those keybinds.

---

## 9. Other `options.txt` options

**Principle: do not duplicate the game's menu.** The game has its own UI, validation, migration between versions and immediate effects. Options edited externally may be overwritten or interpreted differently by the version. We only expose what has **value before the first launch** or **value across instances**.

| Option | Expose? | Reason |
|---|---|---|
| `lang` | **Yes** (in the new instance template and the instance settings; supported by `PendingOptions`) | The first launch already uses the user's language. Format: `pt_br` (1.11+) and `pt_BR` (before) **[to be confirmed: exact version of the switch to lowercase]**. |
| `fullscreen` | **Yes** (via §3.7) | Already a launch option. |
| `key_*` | **Yes** (§8) | Main motivation. |
| `narrator` | Maybe | Avoids the narrator being turned on by accident (Ctrl+B) and the accessibility onboarding screen (`onboardAccessibility`) **[to be confirmed: name and version]**. |
| `fov` | **No** | It is in the game menu. Also, sources disagree about the stored format: the wiki describes an integer from 30–110, but modern code stores the normalized value `(degrees − 70) / 40` (e.g. `fov:0.0`) **[to be confirmed]**. Risk of writing it wrong. |
| `guiScale`, `renderDistance`, `maxFps`, `resourcePacks` | **No** | Game menu. `resourcePacks` has ordering and ID semantics that changed between versions. |
| `lastServer` | No | Internal. |

Alternative valuable feature: **"Copy options from another instance"** (selective: keybinds / language / video / everything). Copying does not require interpreting values, as long as the version is the same. With different versions, only keybinds (via the codec) and language.

---

## 9.1 Play time per instance

**What to show (prototype):**

| Place | Content |
|---|---|
| Library card | A chip with an hourglass and a compact total (`41 h`, `10,532 h`; under 1 h: `25 min`; never played: `—`), plus "played … ago" next to it. |
| Library header | Sum over all visible instances: `11,287 h played`. Honors the active filter (e.g. Fabric only). |
| Instance header | Stats block: **Play time** (`41 h 12 min`), **Last session** (duration + when) and **Sessions**. |
| Sorting | "Sort: Play time" in the Library. The list view gets a "Play time" column. |

**Locale formatting (implemented in `hermes_instance::playtime`):** numbers use the locale's thousands separator — `10,532 h` in en-US, `10.532 h` in pt-BR (`format_thousands`); the `h`/`min` units are the same in both locales.

- `format_card` (Library card): `—` (never played), `25 min`, `41 h 12 min` or `41 h` under 100 h; **from 100 h the minutes are dropped** (`10,532 h`).
- `format_full` (instance header, always with minutes): `41 h 12 min`, `10,532 h 5 min`, `25 min`, `—`.
- `format_total_hours` (Library header, whole hours): `11,287 h` / `11.287 h`. The total respects filters via `total_secs_for(visible folders)`.

**How it is measured (implemented):**

- A session starts when the game process is created and ends when it exits. The launcher measures with a monotonic clock, because it supervises the process inside the Job Object (`PlaytimeTracker::track_until`). Crashes count until the process exits.
- Sessions shorter than **10 s** (startup crash) are recorded in the history but do not add time (`PlayTime::MIN_COUNTED_SECS`).
- Option "Only count while the window is focused" (off by default): pauses counting when the game window loses focus or is minimized. *Not implemented yet.*
- Persistence in `instances/<id>/playtime.toml`: `total_secs`, `sessions`, `last_session { start, duration_secs, exit_code }` and a rolling history of the last **100** sessions (`PlayTime::HISTORY_LIMIT`). The file is written every **60 s** during the session (`CHECKPOINT_INTERVAL`, atomic write) so time is not lost if the launcher closes abruptly. Each checkpoint is derived from the pre-session state + the current session, so repeated checkpoints never double count. A missing or invalid file reads as zero (it is statistics only).
- When **duplicating** an instance, the time resets, with a "keep history" option. When **importing** from Prism/MultiMC, `totalTimePlayed` and `lastTimePlayed` come from `instance.cfg` **[to be confirmed: key names]**. There is nothing to import from the official launcher.
- Play time never leaves the machine (no telemetry).

---

## 10. Open decisions

1. **Default Java provider:** Mojang (faithful to the official launcher, no Linux arm64 nor Java 8 arm64) or Adoptium (more platforms, no Java 8 arm64)? *Implemented:* Mojang → Adoptium per platform; Azul still to be added for Java 8 arm64.
2. **Runtimes for Java 8 instances on Apple Silicon:** native Zulu 8 arm64 or Mojang `jre-legacy` x64 via Rosetta? LWJGL 2 natives have no arm64 build, which may **force** x64 + Rosetta **[to be confirmed]**.
3. **Group inheritance:** worth the complexity in the MVP, or only Global → Instance (current implementation)?
4. **Default GC preset:** the implementation defaults to "G1 (Aikar adapted)"; the official launcher's arguments are available via Custom. Needs a benchmark with real modpacks to confirm.
5. **Automatic ZGC** for `Xmx ≥ 8 GB` and Java 21+? Or opt-in only (current: opt-in, with a note above 12 GB)?
6. **Flag validation:** always before launch (with cache) or only when saving the settings?
7. **Custom commands outside the sandbox:** allow them? With what level of confirmation?
8. **Dedicated GPU on Windows:** writing the preference to the user's registry affects that `javaw.exe` globally. Acceptable only for managed runtimes?
9. ~~**Keybinds on a new instance:** strategy A (apply after the 1st launch) or B (generate with DataVersion)?~~ — **decided:** A, implemented (§8.6). B remains an option for the global template.
10. **Support for snapshots 17w43a–17w49a** in the keybind codec (read-only?).
11. **Uploading logs and crash reports** (mclo.gs or similar): privacy, consent and removal of tokens and user paths.
12. **Source of the version → protocol table** for the ping incompatibility warning.
13. **Global server list** synchronized between instances: worth it?
14. **Editing with the game open:** block completely (current implementation for `options.txt`, `servers.dat` and mods), or allow with "apply on close" (a queue of pending changes, as already done for keybinds on new instances)?
15. **Experimental versions** (Combat Tests, etc.): metadata source and support.
16. **System-installed JDK 24+ under the Windows sandbox:** copy it into the data root on first use, or only offer managed runtimes for those majors (`02-sandbox.md` §2.8)?

---

## Appendix A — Proposed UI fields

### A.1 Instance settings → Java

| Section ("Override") | Field | Type | Default |
|---|---|---|---|
| Installation | Java | dropdown: **Automatic (recommended)** / detected Javas (vendor, version, architecture) / Browse… | Automatic |
| | Download Java automatically when needed | checkbox | on (global) |
| | Skip compatibility check | checkbox | off |
| | Buttons | "Detect again", "Test", "Manage Java…" | — |
| | Indicator | version requirement (e.g. "Requires Java 21") + ✓/⚠ status | — |
| Memory | Maximum memory (Xmx) | slider + MiB field, with a "Recommended" mark | heuristic recommendation (vanilla: 4096) |
| | Minimum memory (Xms) | MiB field | `min(Xmx, 1024)` |
| | PermGen (MiB) | field (visible only for Java ≤ 7) | 128 |
| | Pre-allocate memory (AlwaysPreTouch) | checkbox (advanced) | off |
| JVM arguments | Garbage collector | dropdown: G1 optimized (Aikar) / Generational ZGC (Java 21+) / Shenandoah / Custom | G1 optimized (Aikar) |
| | Additional JVM arguments | multi-line text + Replace/Append mode | empty |
| | Validate arguments | button + automatic validation before launch | on |
| Game | Additional game arguments | text | empty |
| | Auto-join | none / server (address) / world | none |
| Window | Width × Height | 2 fields | 854 × 480 |
| | Start in fullscreen | checkbox | off |
| | Start maximized | checkbox | off |
| | When the game starts, the launcher should | dropdown: keep open / minimize / close and reopen on exit | keep open |
| | Show console on start / on crash | 2 checkboxes | off / on |
| Environment | Environment variables | key/value table (+ view inherited) | empty |
| Commands | Pre-launch command | text | empty |
| | Wrapper command | text | empty |
| | Post-exit command | text | empty |
| | Run commands outside the sandbox | checkbox (advanced, with warning) | off |
| Performance | Prefer dedicated GPU | checkbox | off |
| | Use GameMode (Linux) | checkbox | off |
| | Use MangoHud (Linux) | checkbox | off |

### A.2 Mods

- **Top bar:** search, filter (all / enabled / disabled / with update / with problems), "Add file…", "Browse mods" (opens Discover filtered to Modrinth/CurseForge), "Check for updates", "Update all", "Open folder".
- **List columns:** [enabled checkbox], icon, name, version, authors, mod ID, declared loader, file, size, source (Modrinth/CurseForge/local), status (update available, missing dependency, incompatible).
- **Details panel:** description, links (homepage, sources, issues), dependencies (required / optional / incompatible, with state), "Required by" (reverse), list of available versions with "Switch to this version", actions Enable/Disable, Update, Remove, Show in file explorer.
- **Bulk actions:** enable, disable, remove, update selection.
- **While the instance is running** content stays editable (an info banner explains that new mods load at the next start); a file the game holds open (loaded mod jar, active resource pack) cannot be toggled, removed or updated and reports "in use". Jar mods stay locked.

### A.3 Servers

- **List:** icon, name, address, MOTD (formatted), players (online/max), version, latency, "hidden" indicator and version-incompatibility indicator.
- **Actions:** Add, Edit, Remove, Move up/down (and drag), Refresh status (one/all), **Play on this server**, Copy address.
- **Add/Edit dialog:** Name; Address; Server resource packs (Prompt / Enabled / Disabled → `acceptTextures` absent/1/0); Hidden from the game's list (`hidden`).
- **Footer:** "Editing is only available with the game closed" when applicable; "Copy servers from another instance…".

### A.4 Controls

- **Header:** instance version and detected codec (e.g. "1.13+ format"), search, category filter (Movement, Gameplay, Inventory, Creative, Multiplayer, Miscellaneous, Interface, Debug, Mods), "Show mod keybinds".
- **Rows:** translated name, ID (`key.forward`), current key (key/mouse capture button), modifier (Forge/NeoForge only: None/Shift/Ctrl/Alt), default, "Restore default", conflict indicator (red/grey/yellow) with a tooltip listing the conflicting actions.
- **Global actions:** Restore all defaults, Import from another instance, Apply to the new instance template, Export/Import controls profile (Hermes `.json` file, converted by the version's codec).
- **States:** locked with the game open; "options.txt doesn't exist yet: changes will be applied after the first launch" (strategy A); automatic backup shown ("Last backup: …").

---

## Sources

- minecraft.wiki — *Options.txt (Java Edition)*: https://minecraft.wiki/w/Options.txt_(Java_Edition)
- minecraft.wiki — *Key codes*: https://minecraft.wiki/w/Key_codes
- minecraft.wiki — *Servers.dat format*: https://minecraft.wiki/w/Servers.dat_format
- minecraft.wiki — *Quick Play*: https://minecraft.wiki/w/Quick_Play
- minecraft.wiki — *Client.json* (javaVersion, argument features): https://minecraft.wiki/w/Client.json
- minecraft.wiki — *Java Edition protocol / Server List Ping*: https://minecraft.wiki/w/Java_Edition_protocol/Server_List_Ping
- wiki.vg (archive) — *Game files* (Java runtime manifest): https://wiki.vg/Game_Files
- Mojang runtime manifest (queried on 2026-12-07): https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json
- Adoptium API v3 (queried on 2026-12-07): https://api.adoptium.net/v3/info/available_releases and `/v3/assets/latest/{major}/hotspot`
- Prism Launcher — `launcher/java/JavaUtils.cpp` (detection): https://github.com/PrismLauncher/PrismLauncher/blob/develop/launcher/java/JavaUtils.cpp
- Prism Launcher — `libraries/javacheck/JavaCheck.java`: https://github.com/PrismLauncher/PrismLauncher/blob/develop/libraries/javacheck/JavaCheck.java
- NeoForge — `patches/net/minecraft/client/Options.java.patch` (KeyModifier in options.txt): https://github.com/neoforged/NeoForge/blob/1.21.x/patches/net/minecraft/client/Options.java.patch
- Forge docs — *Key Mappings*: https://docs.minecraftforge.net/en/latest/misc/keymappings/
- OpenJDK JEPs: 439 (generational ZGC, JDK 21), 474 (generational by default, JDK 23), 490 (removal of the non-generational mode, JDK 24), 404/521 (generational Shenandoah), 483/514 (AOT cache): https://openjdk.org/jeps/
- Aikar's flags: https://docs.papermc.io/paper/aikars-flags
- Project crates: `crates/hermes-java` (Part A), `crates/hermes-instance` (Part B), `crates/hermes-platforms` (hashes, packs, icons)
