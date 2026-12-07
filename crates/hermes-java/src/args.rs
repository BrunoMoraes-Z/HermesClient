//! Launcher-generated JVM arguments: memory, PermGen and GC presets (`docs/04` §3.1–3.3).

use hermes_core::instance::GcPreset;
use hermes_core::{Localize, Message};

use crate::model::{JavaInstall, VmKind};

/// Default PermGen size (Java ≤ 7 only).
pub const DEFAULT_PERMGEN_MB: u32 = 128;
/// Minimum accepted `-Xmx`.
const MIN_XMX_MB: u32 = 512;
/// Practical heap limit of a 32-bit JVM.
const MAX_XMX_32BIT_MB: u32 = 1400;
/// Above this, with G1, we suggest ZGC.
const G1_SOFT_CAP_MB: u32 = 12 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Warning,
    Error,
}

/// What is wrong with a memory configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryIssueKind {
    MaxTooLow { min_allowed_mb: u32 },
    MinAboveMax,
    MaxAboveSystemRam { max_mb: u32, ram_mb: u64 },
    LittleRamLeft { max_mb: u32, recommended_mb: u64 },
    Exceeds32BitLimit { limit_mb: u32 },
    VeryLargeHeap,
}

/// A memory configuration problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryIssue {
    pub severity: Severity,
    pub kind: MemoryIssueKind,
}

impl Localize for MemoryIssue {
    fn message(&self) -> Message {
        match self.kind {
            MemoryIssueKind::MaxTooLow { min_allowed_mb } => {
                Message::new("java-memory-max-too-low").arg("min_mb", min_allowed_mb)
            }
            MemoryIssueKind::MinAboveMax => Message::new("java-memory-min-above-max"),
            MemoryIssueKind::MaxAboveSystemRam { max_mb, ram_mb } => {
                Message::new("java-memory-above-system-ram").arg("max_mb", max_mb).arg("ram_mb", ram_mb)
            }
            MemoryIssueKind::LittleRamLeft { max_mb, recommended_mb } => Message::new("java-memory-little-ram-left")
                .arg("max_mb", max_mb)
                .arg("recommended_mb", recommended_mb),
            MemoryIssueKind::Exceeds32BitLimit { limit_mb } => {
                Message::new("java-memory-32-bit-limit").arg("limit_mb", limit_mb)
            }
            MemoryIssueKind::VeryLargeHeap => Message::new("java-memory-very-large-heap"),
        }
    }
}

/// Default client `-Xms`: `min(Xmx, 1024)`.
pub fn default_min_memory(max_mb: u32) -> u32 {
    max_mb.min(1024)
}

/// Memory flags: `-Xms{min}m -Xmx{max}m` and, only for Java ≤ 7, `-XX:PermSize`/`-XX:MaxPermSize`.
/// `min_mb` is clamped to `max_mb`.
pub fn memory_flags(min_mb: u32, max_mb: u32, java_major: u32, permgen_mb: Option<u32>) -> Vec<String> {
    let max_mb = max_mb.max(1);
    let min_mb = min_mb.clamp(1, max_mb);
    let mut flags = vec![format!("-Xms{min_mb}m"), format!("-Xmx{max_mb}m")];
    if java_major <= 7 {
        let perm = permgen_mb.unwrap_or(DEFAULT_PERMGEN_MB).max(64);
        flags.push(format!("-XX:PermSize={perm}m"));
        flags.push(format!("-XX:MaxPermSize={perm}m"));
    }
    flags
}

/// Validates `Xms`/`Xmx` against system RAM and the JVM bitness.
pub fn validate_memory(min_mb: u32, max_mb: u32, system_ram_mb: Option<u64>, jvm_32bit: bool) -> Vec<MemoryIssue> {
    let mut v = Vec::new();
    let mut push = |severity, kind| v.push(MemoryIssue { severity, kind });
    if max_mb < MIN_XMX_MB {
        push(Severity::Error, MemoryIssueKind::MaxTooLow { min_allowed_mb: MIN_XMX_MB });
    }
    if min_mb > max_mb {
        push(Severity::Error, MemoryIssueKind::MinAboveMax);
    }
    if let Some(ram) = system_ram_mb.filter(|r| *r > 0) {
        if u64::from(max_mb) > ram {
            push(Severity::Error, MemoryIssueKind::MaxAboveSystemRam { max_mb, ram_mb: ram });
        } else if u64::from(max_mb) > ram / 2 + ram / 4 {
            push(Severity::Warning, MemoryIssueKind::LittleRamLeft { max_mb, recommended_mb: ram / 2 });
        }
    }
    if jvm_32bit && max_mb > MAX_XMX_32BIT_MB {
        push(Severity::Error, MemoryIssueKind::Exceeds32BitLimit { limit_mb: MAX_XMX_32BIT_MB });
    }
    if max_mb > G1_SOFT_CAP_MB {
        push(Severity::Warning, MemoryIssueKind::VeryLargeHeap);
    }
    v
}

/// Recommended `(Xms, Xmx)` in MiB from system RAM and active mod count (heuristic, `docs/04` §3.1).
/// `system_ram_mb = 0` (unknown) uses only the mod-count heuristic.
pub fn recommend_memory(system_ram_mb: u64, mod_count: u32) -> (u32, u32) {
    let base: u64 = match mod_count {
        0..20 => 4096,
        20..80 => 6144,
        80..200 => 8192,
        _ => 10240,
    };
    let mut max = base;
    if system_ram_mb > 0 {
        // Never more than half of RAM, and keep 4 GB free for the OS, shared GPU memory and the launcher.
        let half = system_ram_mb / 2;
        let leave_free = system_ram_mb.saturating_sub(4096);
        let mut cap = half.min(leave_free);
        if cap < 1024 {
            cap = half.clamp(u64::from(MIN_XMX_MB), 1024);
        }
        max = max.min(cap);
    }
    max = max.min(u64::from(G1_SOFT_CAP_MB));
    // Round down to multiples of 512 MiB.
    let max = ((max / 512) * 512).max(u64::from(MIN_XMX_MB));
    let max = u32::try_from(max).unwrap_or(G1_SOFT_CAP_MB);
    (default_min_memory(max), max)
}

/// Total physical RAM in MiB (via `sysinfo`). `None` if it cannot be read.
pub fn system_ram_mb() -> Option<u64> {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    let total = sys.total_memory() / (1024 * 1024);
    (total > 0).then_some(total)
}

/// Note attached to a GC preset resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GcNote {
    /// Non-HotSpot JVM (e.g. OpenJ9): presets do not apply.
    NotHotSpot,
    /// Generational ZGC needs Java 21+; non-generational ZGC is used.
    ZgcNonGenerational { major: u32 },
    /// No stable ZGC on this Java; G1 is used instead.
    ZgcUnavailable { major: u32 },
    /// No Shenandoah on this Java; G1 is used instead.
    ShenandoahUnavailable { major: u32 },
    /// Oracle JDK builds do not ship Shenandoah.
    ShenandoahOracle,
    /// Large heap with G1: ZGC is usually better.
    LargeHeapPreferZgc,
}

impl Localize for GcNote {
    fn message(&self) -> Message {
        match *self {
            Self::NotHotSpot => Message::new("java-gc-not-hotspot"),
            Self::ZgcNonGenerational { major } => Message::new("java-gc-zgc-non-generational").arg("major", major),
            Self::ZgcUnavailable { major } => Message::new("java-gc-zgc-unavailable").arg("major", major),
            Self::ShenandoahUnavailable { major } => {
                Message::new("java-gc-shenandoah-unavailable").arg("major", major)
            }
            Self::ShenandoahOracle => Message::new("java-gc-shenandoah-oracle"),
            Self::LargeHeapPreferZgc => Message::new("java-gc-large-heap-prefer-zgc"),
        }
    }
}

/// Flags of a GC preset, adapted to the Java version/implementation, plus notes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GcFlags {
    pub flags: Vec<String>,
    pub notes: Vec<GcNote>,
}

fn owned(flags: &[&str]) -> Vec<String> {
    flags.iter().map(|s| (*s).to_owned()).collect()
}

/// G1 with Aikar's flags adapted for the client (no `AlwaysPreTouch`, no marker properties, no
/// `G1RSetUpdatingPauseTimePercent`), scaled for heaps ≥ 12 GB.
fn g1_flags(max_memory_mb: u32) -> Vec<String> {
    let large = max_memory_mb >= G1_SOFT_CAP_MB;
    let (new, max_new, region, reserve, ihop) = if large { (40, 50, 16, 15, 20) } else { (30, 40, 8, 20, 15) };
    let mut f = owned(&["-XX:+UseG1GC", "-XX:+ParallelRefProcEnabled", "-XX:MaxGCPauseMillis=200"]);
    // G1NewSizePercent/G1MaxNewSizePercent are experimental: the unlock must come first.
    f.push("-XX:+UnlockExperimentalVMOptions".into());
    f.push("-XX:+DisableExplicitGC".into());
    f.push(format!("-XX:G1NewSizePercent={new}"));
    f.push(format!("-XX:G1MaxNewSizePercent={max_new}"));
    f.push(format!("-XX:G1HeapRegionSize={region}M"));
    f.push(format!("-XX:G1ReservePercent={reserve}"));
    f.extend(owned(&["-XX:G1HeapWastePercent=5", "-XX:G1MixedGCCountTarget=4"]));
    f.push(format!("-XX:InitiatingHeapOccupancyPercent={ihop}"));
    f.extend(owned(&[
        "-XX:G1MixedGCLiveThresholdPercent=90",
        "-XX:SurvivorRatio=32",
        "-XX:+PerfDisableSharedMem",
        "-XX:MaxTenuringThreshold=1",
    ]));
    f
}

/// GC preset flags for a `major`/`vm` JVM with a `max_memory_mb` heap.
///
/// - G1: HotSpot 8+ (adapted Aikar flags). Java 7: only `-XX:+UseG1GC`.
/// - ZGC: 21–22 `-XX:+UseZGC -XX:+ZGenerational`; 23+ only `-XX:+UseZGC` (generational is the
///   default and, from 24, the only mode; `ZGenerational` was deprecated in 23 and removed in 24);
///   15–20 non-generational ZGC (with a note); < 15 falls back to G1.
/// - Shenandoah: 12+; 25+ uses generational mode (a product feature since JDK 25); < 12 falls back to G1.
/// - Custom: no flags. Non-HotSpot (OpenJ9): no flags.
pub fn gc_flags(preset: GcPreset, major: u32, vm: VmKind, max_memory_mb: u32) -> GcFlags {
    let mut out = GcFlags::default();
    if preset == GcPreset::Custom {
        return out;
    }
    if vm != VmKind::HotSpot {
        out.notes.push(GcNote::NotHotSpot);
        return out;
    }
    let g1 = || if major >= 8 { g1_flags(max_memory_mb) } else { owned(&["-XX:+UseG1GC"]) };
    match preset {
        GcPreset::Custom => {}
        GcPreset::G1 => out.flags = g1(),
        GcPreset::ZgcGenerational => match major {
            23.. => out.flags = owned(&["-XX:+UseZGC"]),
            21..=22 => out.flags = owned(&["-XX:+UseZGC", "-XX:+ZGenerational"]),
            15..=20 => {
                out.flags = owned(&["-XX:+UseZGC"]);
                out.notes.push(GcNote::ZgcNonGenerational { major });
            }
            _ => {
                out.flags = g1();
                out.notes.push(GcNote::ZgcUnavailable { major });
            }
        },
        GcPreset::Shenandoah => match major {
            25.. => out.flags = owned(&["-XX:+UseShenandoahGC", "-XX:ShenandoahGCMode=generational"]),
            12..=24 => out.flags = owned(&["-XX:+UseShenandoahGC"]),
            _ => {
                out.flags = g1();
                out.notes.push(GcNote::ShenandoahUnavailable { major });
            }
        },
    }
    if preset == GcPreset::G1 && max_memory_mb > G1_SOFT_CAP_MB && major >= 21 {
        out.notes.push(GcNote::LargeHeapPreferZgc);
    }
    out
}

/// Like [`gc_flags`], using a detected installation (adds vendor notes).
pub fn gc_flags_for(preset: GcPreset, java: &JavaInstall, max_memory_mb: u32) -> GcFlags {
    let mut out = gc_flags(preset, java.major, java.vm, max_memory_mb);
    if preset == GcPreset::Shenandoah && java.vendor.to_ascii_lowercase().contains("oracle") && java.major >= 12 {
        out.notes.push(GcNote::ShenandoahOracle);
    }
    out
}
