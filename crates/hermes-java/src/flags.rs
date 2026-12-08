//! JVM argument validation against the real Java and sanitization of dangerous flags
//! (`docs/04` §3.5 and `docs/02-sandbox.md` R-JVMARGS).

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use hermes_core::{Localize, Message};

use crate::Result;
use crate::args::Severity;
use crate::model::probe_binary_for;
use crate::probe::run_capture;

/// Timeout of `java <args> -version`.
const VALIDATE_TIMEOUT: Duration = Duration::from_secs(10);

/// Why the JVM rejected (or warned about) a flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagProblem {
    /// Argument does not start with `-` (it would be taken as the main class).
    NotAnOption,
    Unrecognized,
    NeedsUnlockExperimental,
    NeedsUnlockDiagnostic,
    InvalidValue,
    InvalidMaxHeap,
    InvalidInitialHeap,
    InitialHeapAboveMax,
    MultipleCollectors,
    /// Option not supported by this Java build (e.g. Shenandoah on Oracle JDK).
    NotSupported,
    /// Option removed in this Java: ignored, can be deleted.
    Removed,
    /// Option deprecated in this Java: still works, should be removed.
    Deprecated,
    /// The JVM did not start and no specific flag was identified.
    JvmFailed,
}

/// A flag rejected (or warned about) by the JVM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidFlag {
    /// Offending argument as passed (or the option name, when it could not be matched).
    pub flag: String,
    /// Index of the argument in `args`, when identified.
    pub arg_index: Option<usize>,
    /// JVM output line that reported the problem.
    pub line: String,
    pub problem: FlagProblem,
    pub severity: Severity,
}

impl Localize for InvalidFlag {
    fn message(&self) -> Message {
        let id = match self.problem {
            FlagProblem::NotAnOption => "java-flag-not-an-option",
            FlagProblem::Unrecognized => "java-flag-unrecognized",
            FlagProblem::NeedsUnlockExperimental => "java-flag-needs-unlock-experimental",
            FlagProblem::NeedsUnlockDiagnostic => "java-flag-needs-unlock-diagnostic",
            FlagProblem::InvalidValue => "java-flag-invalid-value",
            FlagProblem::InvalidMaxHeap => "java-flag-invalid-max-heap",
            FlagProblem::InvalidInitialHeap => "java-flag-invalid-initial-heap",
            FlagProblem::InitialHeapAboveMax => "java-flag-initial-heap-above-max",
            FlagProblem::MultipleCollectors => "java-flag-multiple-collectors",
            FlagProblem::NotSupported => "java-flag-not-supported",
            FlagProblem::Removed => "java-flag-removed",
            FlagProblem::Deprecated => "java-flag-deprecated",
            FlagProblem::JvmFailed => "java-flag-jvm-failed",
        };
        Message::new(id).arg("flag", self.flag.as_str()).arg("line", self.line.as_str())
    }
}

/// Runs `java <args> -version` and returns rejected flags. Empty list = arguments accepted.
/// Accepts `javaw.exe` (uses the sibling `java.exe` to capture output).
pub async fn validate_jvm_args(java: &Path, args: &[String]) -> Result<Vec<InvalidFlag>> {
    // An argument without `-` would be taken as the main class, and `-version` would become a program argument.
    let stray: Vec<InvalidFlag> = args
        .iter()
        .enumerate()
        .filter(|(_, a)| !a.starts_with('-'))
        .map(|(i, a)| InvalidFlag {
            flag: a.clone(),
            arg_index: Some(i),
            line: String::new(),
            problem: FlagProblem::NotAnOption,
            severity: Severity::Error,
        })
        .collect();
    if !stray.is_empty() {
        return Ok(stray);
    }
    let mut full = args.to_vec();
    full.push("-version".into());
    let out = run_capture(&probe_binary_for(java), &full, VALIDATE_TIMEOUT).await?;
    Ok(parse_jvm_errors(args, &format!("{}\n{}", out.stderr, out.stdout), out.success))
}

/// Parses the output of `java <args> -version`. `success` = exit code 0.
pub fn parse_jvm_errors(args: &[String], output: &str, success: bool) -> Vec<InvalidFlag> {
    use FlagProblem as P;
    let mut found: Vec<InvalidFlag> = Vec::new();
    let push = |found: &mut Vec<InvalidFlag>, name: &str, line: &str, problem: FlagProblem, severity: Severity| {
        let idx = match_arg(args, name);
        let flag = idx.map(|i| args[i].clone()).unwrap_or_else(|| name.to_owned());
        if !found.iter().any(|f| f.flag == flag && f.severity == severity) {
            found.push(InvalidFlag { flag, arg_index: idx, line: line.trim().to_owned(), problem, severity });
        }
    };
    let lines: Vec<&str> = output.lines().collect();
    for raw in &lines {
        let line = raw.trim();
        let lower = line.to_ascii_lowercase();
        if let Some(name) = quoted_after(line, "Unrecognized VM option '") {
            push(&mut found, name, line, P::Unrecognized, Severity::Error);
        } else if let Some(rest) = line.strip_prefix("Unrecognized option: ") {
            push(&mut found, rest.trim(), line, P::Unrecognized, Severity::Error);
        } else if let Some(name) = quoted_after(line, "Improperly specified VM option '") {
            push(&mut found, name, line, P::InvalidValue, Severity::Error);
        } else if let Some(name) = quoted_after(line, "VM option '") {
            if line.contains("is experimental") {
                push(&mut found, name, line, P::NeedsUnlockExperimental, Severity::Error);
            } else if line.contains("is diagnostic") {
                push(&mut found, name, line, P::NeedsUnlockDiagnostic, Severity::Error);
            }
        } else if let Some(rest) = line.strip_prefix("Invalid maximum heap size: ") {
            push(&mut found, rest.trim(), line, P::InvalidMaxHeap, Severity::Error);
        } else if let Some(rest) = line.strip_prefix("Invalid initial heap size: ") {
            push(&mut found, rest.trim(), line, P::InvalidInitialHeap, Severity::Error);
        } else if line.starts_with("Initial heap size set to a larger value than the maximum heap size") {
            push(&mut found, "-Xms", line, P::InitialHeapAboveMax, Severity::Error);
        } else if line.starts_with("Multiple garbage collectors selected")
            || line.starts_with("Conflicting collector combinations")
        {
            for a in args.iter().filter(|a| is_gc_selector(a)) {
                push(&mut found, a, line, P::MultipleCollectors, Severity::Error);
            }
        } else if let Some(rest) = line.strip_prefix("Option ").filter(|_| line.contains(" not supported")) {
            let name = rest.split_whitespace().next().unwrap_or(rest);
            push(&mut found, name, line, P::NotSupported, Severity::Error);
        } else if let Some(pos) = lower.find("ignoring option ") {
            let name = line[pos + "ignoring option ".len()..].split([';', ' ']).next().unwrap_or("");
            push(&mut found, name, line, P::Removed, Severity::Warning);
        } else if let Some(rest) = line.split("warning: Option ").nth(1).filter(|r| r.contains("was deprecated")) {
            let name = rest.split_whitespace().next().unwrap_or("");
            push(&mut found, name, line, P::Deprecated, Severity::Warning);
        }
    }
    if !success && !found.iter().any(|f| f.severity == Severity::Error) {
        let line = lines
            .iter()
            .map(|l| l.trim())
            .find(|l| {
                !l.is_empty()
                    && !l.starts_with("Error: Could not create")
                    && !l.starts_with("Error: A fatal exception")
                    && !l.starts_with("Error occurred during initialization of VM")
            })
            .unwrap_or("");
        found.push(InvalidFlag {
            flag: String::new(),
            arg_index: None,
            line: line.to_owned(),
            problem: P::JvmFailed,
            severity: Severity::Error,
        });
    }
    found
}

fn quoted_after<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let start = line.find(prefix)? + prefix.len();
    let rest = &line[start..];
    rest.find('\'').map(|end| &rest[..end])
}

/// `-XX` option name without `+`/`-` and without `=value`.
fn xx_name(arg: &str) -> Option<&str> {
    let body = arg.strip_prefix("-XX:")?;
    let body = body.trim_start_matches(['+', '-']);
    Some(body.split('=').next().unwrap_or(body))
}

/// Finds the index of the argument named by the JVM (`FooBar`, `FooBar=1`, `-Xmx2x`, `-XX:+UseZGC`).
fn match_arg(args: &[String], name: &str) -> Option<usize> {
    if let Some(i) = args.iter().position(|a| a == name) {
        return Some(i);
    }
    let bare = name.trim_start_matches("-XX:").trim_start_matches(['+', '-']);
    let bare = bare.split('=').next().unwrap_or(bare);
    if bare.is_empty() {
        return None;
    }
    if let Some(i) = args.iter().rposition(|a| xx_name(a) == Some(bare)) {
        return Some(i);
    }
    // Generic `-Xms`: last argument with that prefix.
    args.iter().rposition(|a| name.starts_with('-') && a.starts_with(name))
}

fn is_gc_selector(arg: &str) -> bool {
    arg.starts_with("-XX:+")
        && matches!(
            xx_name(arg),
            Some(
                "UseG1GC"
                    | "UseZGC"
                    | "UseShenandoahGC"
                    | "UseParallelGC"
                    | "UseSerialGC"
                    | "UseConcMarkSweepGC"
                    | "UseEpsilonGC"
                    | "UseParallelOldGC"
            )
        )
}

/// Why the sanitizer removed an argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovalReason {
    /// `-XX:OnError`, `-XX:OnOutOfMemoryError`: run OS commands.
    RunsCommands,
    /// `-javaagent`, `-agentpath`, `-agentlib`, `-Xrun`: load arbitrary code.
    LoadsAgent,
    /// `-Xbootclasspath*`, `--patch-module`: replace core Java classes.
    AltersBootClasses,
    /// `java.ext.dirs`, `java.endorsed.dirs`, `sun.boot.*`: alter internal Java paths.
    AltersInternalPaths,
    /// `@argfile`, `-XX:VMOptionsFile`, `-XX:Flags`: read more flags from a file, hiding them.
    ReadsFlagsFromFile,
    /// `-XX:+IgnoreUnrecognizedVMOptions`: hides flag errors.
    HidesErrors,
    /// `-cp`, `-jar`, `--module-path`...: the classpath is owned by the launcher.
    OverridesClasspath,
    /// Native library path outside the instance folder.
    NativePathOutsideInstance,
}

/// An argument removed by the sanitizer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedArg {
    pub arg: String,
    pub reason: RemovalReason,
}

impl Localize for RemovedArg {
    fn message(&self) -> Message {
        let id = match self.reason {
            RemovalReason::RunsCommands => "java-arg-removed-runs-commands",
            RemovalReason::LoadsAgent => "java-arg-removed-loads-agent",
            RemovalReason::AltersBootClasses => "java-arg-removed-boot-classes",
            RemovalReason::AltersInternalPaths => "java-arg-removed-internal-paths",
            RemovalReason::ReadsFlagsFromFile => "java-arg-removed-flags-file",
            RemovalReason::HidesErrors => "java-arg-removed-hides-errors",
            RemovalReason::OverridesClasspath => "java-arg-removed-classpath",
            RemovalReason::NativePathOutsideInstance => "java-arg-removed-native-path",
        };
        Message::new(id).arg("arg", self.arg.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SanitizeReport {
    pub kept: Vec<String>,
    pub removed: Vec<RemovedArg>,
}

/// Native library path properties: only accepted when pointing inside the instance.
const NATIVE_PATH_PROPS: [&str; 4] =
    ["java.library.path", "jna.library.path", "jna.boot.library.path", "org.lwjgl.librarypath"];

/// Removes dangerous flags coming from modpacks / untrusted configs (R-JVMARGS): command
/// execution (`-XX:OnError`, `-XX:OnOutOfMemoryError`), agents (`-javaagent`, `-agentpath`,
/// `-agentlib`, `-Xrun`), boot class path changes (`-Xbootclasspath*`, `--patch-module`,
/// `java.ext.dirs`/`java.endorsed.dirs`), native library paths outside `instance_dir`,
/// indirect flag injection (`@argfile`, `-XX:VMOptionsFile`, `-XX:Flags`), classpath overrides
/// (`-cp`, `-classpath`, `--class-path`, `-jar`, `-p`, `--module-path`) and
/// `-XX:+IgnoreUnrecognizedVMOptions`. Matching is case-insensitive.
pub fn sanitize_jvm_args(args: &[String], instance_dir: &Path) -> SanitizeReport {
    use RemovalReason as R;
    let mut report = SanitizeReport::default();
    let base = normalize(instance_dir);
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let lower = arg.to_ascii_lowercase();
        let reason = if starts_any(&lower, &["-xx:onerror", "-xx:onoutofmemoryerror"]) {
            Some(R::RunsCommands)
        } else if starts_any(&lower, &["-javaagent", "-agentpath", "-agentlib", "-xrun"]) {
            Some(R::LoadsAgent)
        } else if starts_any(&lower, &["-xbootclasspath", "--patch-module"]) {
            Some(R::AltersBootClasses)
        } else if starts_any(
            &lower,
            &["-djava.ext.dirs", "-djava.endorsed.dirs", "-dsun.boot.library.path", "-dsun.boot.class.path"],
        ) {
            Some(R::AltersInternalPaths)
        } else if lower.starts_with('@') || starts_any(&lower, &["-xx:vmoptionsfile", "-xx:flags="]) {
            Some(R::ReadsFlagsFromFile)
        } else if lower == "-xx:+ignoreunrecognizedvmoptions" {
            Some(R::HidesErrors)
        } else if matches!(
            lower.as_str(),
            "-cp" | "-classpath" | "--class-path" | "-jar" | "-p" | "--module-path" | "--upgrade-module-path"
        ) {
            // These options consume the next argument.
            let shown = match iter.next() {
                Some(v) => format!("{arg} {v}"),
                None => arg.clone(),
            };
            report.removed.push(RemovedArg { arg: shown, reason: R::OverridesClasspath });
            continue;
        } else if starts_any(
            &lower,
            &["--class-path=", "--module-path=", "--upgrade-module-path=", "-djava.class.path="],
        ) {
            Some(R::OverridesClasspath)
        } else if let Some(value) = native_path_value(arg) {
            (!paths_inside(value, &base)).then_some(R::NativePathOutsideInstance)
        } else {
            None
        };
        match reason {
            Some(reason) => report.removed.push(RemovedArg { arg: arg.clone(), reason }),
            None => report.kept.push(arg.clone()),
        }
    }
    report
}

fn starts_any(s: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|p| s.starts_with(p))
}

fn native_path_value(arg: &str) -> Option<&str> {
    let body = arg.strip_prefix("-D")?;
    let (key, value) = body.split_once('=').unwrap_or((body, ""));
    NATIVE_PATH_PROPS.iter().any(|p| p.eq_ignore_ascii_case(key)).then_some(value)
}

/// Every entry (`;`-separated on Windows, `:` elsewhere) stays inside `base`.
/// Relative entries are resolved from `base` (the game working directory).
fn paths_inside(value: &str, base: &Path) -> bool {
    std::env::split_paths(value).filter(|p| !p.as_os_str().is_empty()).all(|p| {
        let abs = if p.is_absolute() || p.has_root() { p } else { base.join(p) };
        normalize(&abs).starts_with(base)
    })
}

/// Lexical normalization (resolves `.` and `..` without touching the disk).
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Kind of conflict between free-form arguments and launcher settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    /// `-Xmx`/`-Xms` in free arguments while the memory field is active.
    MemoryFlags,
    /// More than one garbage collector selected.
    MultipleCollectors,
    /// Arguments select a collector while a GC preset is also active.
    CollectorWithPreset,
}

/// A conflict between free-form arguments and launcher settings (warning for the UI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagConflict {
    pub args: Vec<String>,
    pub kind: ConflictKind,
}

impl Localize for FlagConflict {
    fn message(&self) -> Message {
        let id = match self.kind {
            ConflictKind::MemoryFlags => "java-conflict-memory-flags",
            ConflictKind::MultipleCollectors => "java-conflict-multiple-collectors",
            ConflictKind::CollectorWithPreset => "java-conflict-collector-with-preset",
        };
        Message::new(id).arg("args", self.args.join(" "))
    }
}

/// Detects conflicts: memory flags while the memory field is active, more than one collector,
/// and collector flags alongside an active GC preset.
pub fn find_conflicts(args: &[String], memory_managed: bool, gc_preset_active: bool) -> Vec<FlagConflict> {
    let mut v = Vec::new();
    if memory_managed {
        let mem: Vec<String> =
            args.iter().filter(|a| a.starts_with("-Xmx") || a.starts_with("-Xms")).cloned().collect();
        if !mem.is_empty() {
            v.push(FlagConflict { args: mem, kind: ConflictKind::MemoryFlags });
        }
    }
    let gcs: Vec<String> = args.iter().filter(|a| is_gc_selector(a)).cloned().collect();
    if gcs.len() > 1 {
        v.push(FlagConflict { args: gcs, kind: ConflictKind::MultipleCollectors });
    } else if gc_preset_active && !gcs.is_empty() {
        v.push(FlagConflict { args: gcs, kind: ConflictKind::CollectorWithPreset });
    }
    v
}
