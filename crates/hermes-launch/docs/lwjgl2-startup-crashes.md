# Intermittent start-up crashes of LWJGL 2 versions (Minecraft ≤ 1.12.2)

Investigated 2026-12-07 on Windows 11 Pro 10.0.26200, RTX 5070 Ti (driver 32.0.16.2101), Mojang
Java 8u51, vanilla 1.12.2 (LWJGL 2.9.4-nightly-20150209), with `tests/e2e.rs`
(`e2e_vanilla_1_12_2`) and a private data root. About 1 in 3 launches failed. There were **two
independent causes**.

## 1. `EXCEPTION_ACCESS_VIOLATION` in `OpenAL64.dll` (LWJGL 2 bug)

Evidence (`hs_err_pid*.log` of the reported crash): the faulting thread is paulscode's sound
thread in `ALC10.nalcCreateContext` ← `AL.create()`. The faulting loop in `OpenAL64.dll+0x11066`
walks the context attribute list in pairs looking for a zero key; `RSI` (list start) was
`malloc block + 28` and the read that faulted was 7,582 pairs later, at the first unmapped page.

Cause: LWJGL 2's `ALCcontext.createAttributeList` fills a 7-int direct buffer
(`FREQUENCY, 44100, REFRESH, 60, SYNC, 0, 0`) and returns it **without `flip()`**;
`ALC10.alcCreateContext` passes `MemoryUtil.getAddress(buffer)` = address + position, i.e. a
pointer just past the 28-byte allocation (verified with `javap` on the 2.9.4 jar). OpenAL Soft
then parses whatever the C heap holds after the buffer. Usually a zero key comes soon and OpenAL
uses its defaults; if the garbage is non-zero up to an unmapped page, the game crashes. A probe
calling the real `createAttributeList` 100,000 times found a non-zero first "key" in 0.4 % of
lists on Java 8 and 3.7 % on Java 21. The bug is not sandbox-specific (it depends on heap
layout), it only got noticed there.

Fix (`prepare.rs`, `LWJGL2_OPENAL_WORKAROUND`): when `org.lwjgl.lwjgl:lwjgl:2.*` is on the
classpath, add `-Dsun.nio.PageAlignDirectMemory=true`. The JDK then allocates
`capacity + page size` for every direct buffer, zeroes all of it and aligns the buffer inside
the block, so at least 16 zeroed bytes always follow the buffer: OpenAL reads a zero key at once
(same result as every non-crashing run). Same probe with the flag: 0 non-zero keys in 100,000
lists on Java 8 and Java 21. Cost: one extra page per direct buffer.

Alternatives rejected: a newer OpenAL Soft build (it parses the list the same way), an
`alsoft.ini` or capability (the read happens before any configuration or device access),
bytecode-patching LWJGL (needs an agent on every LWJGL 2 launch for a one-line bug).

## 2. `STATUS_INVALID_HANDLE` (0xC0000008) during `Display.create` (strict handle checks)

The failures that actually dominated the measurements: the game exits with code
`3221225480` right after `LWJGL Version: 2.9.4`, no `hs_err`, no crash report.

| Launch (12 runs each unless stated) | Failures |
|---|---|
| Balanced (AppContainer + mitigations incl. strict handle checks) | 4 × 0xC0000008 |
| Off (Job only, same mitigations) | 5 × 0xC0000008 |
| Off, `process_mitigations = false` | 0 |
| Same command started directly (no Hermes): plain / fresh `LOCALAPPDATA` / `SEM_NOGPFAULTERRORBOX` / stdio pipes | 0 / 0 / 0 / 0 |
| Balanced, `process_mitigations = false` (no mitigation attribute at all) | 2 × 0xC0000008 |
| Balanced with strict handle checks **ALWAYS_OFF** + fix 1 (15 runs) | **0** |
| Off with strict handle checks **ALWAYS_OFF** + fix 1 (10 runs) | **0** |

`PROCESS_CREATION_MITIGATION_POLICY_STRICT_HANDLE_CHECKS_ALWAYS_ON` turns any use of an invalid
handle into a non-continuable exception; something in the window/GL initialisation path (GPU
driver, LWJGL 2 window code) touches a stale handle on some runs. Without the mitigation
attribute an AppContainer process still failed, so the policy must be explicitly **off**
(`ALWAYS_OFF`), not just omitted. Fix: `hermes-sandbox` `cmdline.rs` sets
`STRICT_HANDLE_CHECKS_ALWAYS_OFF` in `BASE_MITIGATIONS` (all profiles); see
`docs/02-sandbox.md` §2.1.6.

## Reproducing

```text
$env:HERMES_E2E="1"; $env:HERMES_E2E_ROOT="<private temp root>"; $env:HERMES_E2E_NO_SCREENSHOT="1"
$env:HERMES_E2E_PROFILE="balanced"   # or off / strict; HERMES_E2E_NO_MITIGATIONS=1 for diagnostics
cargo test -p hermes-launch --test e2e e2e_vanilla_1_12_2 -- --ignored --exact --nocapture
```

Run it in a loop and count exit codes (`3221225480` = strict handle checks, `hs_err_pid*.log`
naming `OpenAL64.dll` = the LWJGL 2 attribute-list bug).
