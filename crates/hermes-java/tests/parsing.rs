//! Parsing, selection, sanitizer and preset tests (offline; fixtures captured from real JVMs).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use hermes_core::instance::GcPreset;
use hermes_core::{LoaderKind, Localize};
use hermes_java::*;

fn fixture(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn parses_show_settings_temurin_25() {
    let r = parse_show_settings(&fixture("settings-temurin-25.txt")).unwrap();
    assert_eq!(r.version, "25.0.1");
    assert_eq!(r.major, 25);
    assert_eq!(r.vendor, "Eclipse Adoptium");
    assert_eq!(r.arch(), Arch::X64);
    assert_eq!(r.home, PathBuf::from(r"C:\Program Files\Java\jdk-25"));
    assert_eq!(r.bits, Some(64));
    assert_eq!(r.vm_name, "OpenJDK 64-Bit Server VM");
}

#[test]
fn parses_show_settings_oracle_8() {
    let text = fixture("settings-oracle-8.txt");
    let r = parse_show_settings(&text).unwrap();
    assert_eq!(r.version, "1.8.0_431");
    assert_eq!(r.major, 8);
    assert_eq!(r.vendor, "Oracle Corporation");
    assert_eq!(r.arch(), Arch::X64);
    assert_eq!(r.home, PathBuf::from(r"C:\Program Files\Java\jre1.8.0_431"));
    // Multi-line values must not leak continuation lines as properties.
    let props = parse_properties(&text);
    assert!(props.keys().all(|k| !k.contains('\\')));
    assert!(props["java.library.path"].starts_with(r"C:\Program Files\Java\jre1.8.0_431\bin"));
}

#[test]
fn parses_show_settings_microsoft_11() {
    let r = parse_show_settings(&fixture("settings-microsoft-11.txt")).unwrap();
    assert_eq!(r.major, 11);
    assert_eq!(r.vendor, "Microsoft");
    let install = r.into_install(Path::new("java"), JavaSource::Path);
    assert_eq!(install.vm, VmKind::HotSpot);
}

#[test]
fn rejects_garbage_output() {
    assert!(parse_show_settings("Error: could not open `C:\\x\\jvm.cfg'").is_none());
    assert!(parse_show_settings("").is_none());
}

#[test]
fn parses_release_files() {
    let r = parse_release(&fixture("release-temurin-25.txt"));
    assert_eq!(r.java_version.as_deref(), Some("25.0.1"));
    assert_eq!(r.implementor.as_deref(), Some("Eclipse Adoptium"));
    assert_eq!(r.arch(), Some(Arch::X64));
    assert_eq!(r.major(), Some(25));
    assert_eq!(r.jvm_variant.as_deref(), Some("Hotspot"));

    let r = parse_release(&fixture("release-oracle-8.txt"));
    assert_eq!(r.major(), Some(8));
    assert_eq!(r.implementor, None);
    assert_eq!(r.os_arch.as_deref(), Some("amd64"));
}

#[test]
fn reads_release_from_home() {
    let dir = tempfile::tempdir().unwrap();
    assert!(read_release(dir.path()).is_none());
    std::fs::write(dir.path().join("release"), "JAVA_VERSION=\"17.0.2\"\nOS_ARCH=\"aarch64\"\n").unwrap();
    let r = read_release(dir.path()).unwrap();
    assert_eq!((r.major(), r.arch()), (Some(17), Some(Arch::Arm64)));
}

// ---- JVM flag errors (real outputs) ----

fn one(args_: &[&str], fixture_name: &str, success: bool) -> Vec<InvalidFlag> {
    parse_jvm_errors(&args(args_), &fixture(fixture_name), success)
}

#[test]
fn flags_unrecognized() {
    let f = one(&["-Xmx2G", "-XX:+FooBar"], "flags-unrecognized-25.txt", false);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].flag, "-XX:+FooBar");
    assert_eq!(f[0].arg_index, Some(1));
    assert_eq!(f[0].problem, FlagProblem::Unrecognized);
    assert_eq!(f[0].line, "Unrecognized VM option 'FooBar'");

    let f = one(&["--frobnicate"], "flags-unrecognized-launcher-25.txt", false);
    assert_eq!((f[0].flag.as_str(), f[0].problem), ("--frobnicate", FlagProblem::Unrecognized));
}

#[test]
fn flags_experimental_and_improper() {
    let f = one(&["-XX:G1NewSizePercent=20"], "flags-experimental-25.txt", false);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].problem, FlagProblem::NeedsUnlockExperimental);
    assert_eq!(f[0].arg_index, Some(0));

    let f = one(&["-XX:MaxGCPauseMillis=abc"], "flags-improper-25.txt", false);
    assert_eq!(f[0].problem, FlagProblem::InvalidValue);
    assert_eq!(f[0].arg_index, Some(0));
}

#[test]
fn flags_permgen_by_version() {
    let f = one(&["-XX:MaxPermSize=128m", "-XX:+UseG1GC"], "flags-permgen-8.txt", true);
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].problem, f[0].severity), (FlagProblem::Removed, Severity::Warning));
    assert_eq!(f[0].arg_index, Some(0));

    let f = one(&["-XX:MaxPermSize=128m"], "flags-permgen-25.txt", false);
    assert_eq!((f[0].problem, f[0].severity), (FlagProblem::Unrecognized, Severity::Error));
}

#[test]
fn flags_zgenerational_by_version() {
    let a = ["-XX:+UseZGC", "-XX:+ZGenerational"];
    assert!(one(&a, "flags-zgen-21.txt", true).is_empty());
    let f = one(&a, "flags-zgen-23.txt", true);
    assert_eq!((f[0].flag.as_str(), f[0].problem), ("-XX:+ZGenerational", FlagProblem::Deprecated));
    let f = one(&a, "flags-zgen-25.txt", true);
    assert_eq!((f[0].flag.as_str(), f[0].problem), ("-XX:+ZGenerational", FlagProblem::Removed));
}

#[test]
fn flags_collectors_heap_and_support() {
    let f = one(&["-XX:+UseG1GC", "-XX:+UseZGC"], "flags-multigc-25.txt", false);
    assert_eq!(f.len(), 2);
    assert!(f.iter().all(|x| x.problem == FlagProblem::MultipleCollectors));

    let f = one(&["-Xmx2x"], "flags-badxmx-25.txt", false);
    assert_eq!((f[0].arg_index, f[0].problem), (Some(0), FlagProblem::InvalidMaxHeap));

    let f = one(&["-Xms4g", "-Xmx1g"], "flags-xms-gt-xmx-25.txt", false);
    assert_eq!((f[0].flag.as_str(), f[0].problem), ("-Xms4g", FlagProblem::InitialHeapAboveMax));

    let f = one(&["-XX:+UseShenandoahGC"], "flags-shenandoah-oracle-21.txt", false);
    assert_eq!((f[0].flag.as_str(), f[0].problem), ("-XX:+UseShenandoahGC", FlagProblem::NotSupported));

    let f = one(&["-XX:+UseZGC"], "flags-zgc-8.txt", false);
    assert_eq!(f[0].problem, FlagProblem::Unrecognized);

    assert!(one(&["-XX:+UseShenandoahGC", "-XX:ShenandoahGCMode=generational"], "flags-shen-25.txt", true).is_empty());
}

#[test]
fn flags_unknown_failure_is_reported() {
    let f = parse_jvm_errors(&args(&["-Xss1"]), "Error occurred during initialization of VM\nToo small stack\n", false);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].problem, FlagProblem::JvmFailed);
    assert_eq!(f[0].line, "Too small stack");
}

// ---- Sanitizer ----

#[test]
fn sanitizer_removes_dangerous_flags() {
    let inst =
        if cfg!(windows) { PathBuf::from(r"C:\data\instances\pack") } else { PathBuf::from("/data/instances/pack") };
    let inside = inst.join("natives").display().to_string();
    let input = args(&[
        "-Xmx4G",
        "-XX:OnError=calc.exe",
        "-XX:OnOutOfMemoryError=sh -c evil",
        "-javaagent:evil.jar",
        "-JAVAAGENT:evil.jar",
        "-agentpath:/tmp/x.so",
        "-agentlib:jdwp=transport=dt_socket",
        "-Xrunhprof",
        "-Xbootclasspath/a:evil.jar",
        "--patch-module=java.base=evil.jar",
        "-Djava.ext.dirs=/tmp",
        "@args.txt",
        "-XX:VMOptionsFile=/tmp/f",
        "-XX:+IgnoreUnrecognizedVMOptions",
        "-cp",
        "evil.jar",
        "-Djava.library.path=/usr/lib/evil",
        "-Djava.library.path=natives/../../../escape",
        "-Dfile.encoding=UTF-8",
        "-XX:+UseG1GC",
    ]);
    let mut input = input;
    input.push(format!("-Djava.library.path={inside}"));
    input.push("-Djava.library.path=natives".into());
    let r = sanitize_jvm_args(&input, &inst);
    assert_eq!(
        r.kept,
        vec![
            "-Xmx4G".to_owned(),
            "-Dfile.encoding=UTF-8".into(),
            "-XX:+UseG1GC".into(),
            format!("-Djava.library.path={inside}"),
            "-Djava.library.path=natives".into()
        ]
    );
    assert_eq!(r.removed.len(), 16, "{:?}", r.removed);
    let reason = |a: &str| r.removed.iter().find(|x| x.arg == a).map(|x| x.reason);
    assert_eq!(reason("-XX:OnError=calc.exe"), Some(RemovalReason::RunsCommands));
    assert_eq!(reason("-JAVAAGENT:evil.jar"), Some(RemovalReason::LoadsAgent));
    assert_eq!(reason("-cp evil.jar"), Some(RemovalReason::OverridesClasspath));
    assert_eq!(reason("-Djava.library.path=/usr/lib/evil"), Some(RemovalReason::NativePathOutsideInstance));
    assert_eq!(reason("-Djava.library.path=natives/../../../escape"), Some(RemovalReason::NativePathOutsideInstance));
    assert_eq!(reason("@args.txt"), Some(RemovalReason::ReadsFlagsFromFile));
}

#[test]
fn conflicts_are_detected() {
    let c = find_conflicts(&args(&["-Xmx8G", "-XX:+UseG1GC", "-XX:+UseZGC"]), true, true);
    let kinds: Vec<_> = c.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, vec![ConflictKind::MemoryFlags, ConflictKind::MultipleCollectors]);
    let c = find_conflicts(&args(&["-XX:+UseZGC"]), false, true);
    assert_eq!(c[0].kind, ConflictKind::CollectorWithPreset);
    assert!(find_conflicts(&args(&["-XX:+UseZGC"]), true, false).is_empty());
}

// ---- Selection ----

fn install(major: u32, version: &str, vendor: &str, arch: Arch, source: JavaSource) -> JavaInstall {
    JavaInstall {
        path: PathBuf::from(format!("/jvm/{vendor}-{version}-{arch}/bin/java")),
        home: PathBuf::from(format!("/jvm/{vendor}-{version}-{arch}")),
        major,
        version: version.into(),
        vendor: vendor.into(),
        arch,
        vm: VmKind::HotSpot,
        source,
        other_sources: Vec::new(),
    }
}

fn prefs(arch: Arch) -> SelectPrefs {
    SelectPrefs { os_arch: arch, java8_only: false, allow_newer: true }
}

#[test]
fn selects_exact_major_preferring_managed_native_and_patch() {
    let list = vec![
        install(17, "17.0.2", "Eclipse Adoptium", Arch::X64, JavaSource::Path),
        install(21, "21.0.2", "Eclipse Adoptium", Arch::X64, JavaSource::Registry),
        install(21, "21.0.5", "Eclipse Adoptium", Arch::X64, JavaSource::Common),
        install(21, "21.0.9", "Some Vendor", Arch::X86, JavaSource::Common),
        install(25, "25.0.1", "Eclipse Adoptium", Arch::X64, JavaSource::Managed),
    ];
    let p = prefs(Arch::X64);
    assert_eq!(select_for(21, &list, &p).unwrap().version, "21.0.5");
    let mut with_managed = list.clone();
    with_managed.push(install(21, "21.0.1", "Mojang", Arch::X64, JavaSource::Managed));
    assert_eq!(select_for(21, &with_managed, &p).unwrap().source, JavaSource::Managed);
    // No 16: the lowest newer major (17) is used.
    assert_eq!(select_for(16, &list, &p).unwrap().major, 17);
    // Nothing for 8: never pick a newer Java for legacy versions.
    assert!(select_for(8, &list, &p).is_none());
    // Nothing older is ever chosen.
    assert!(select_for(26, &list, &p).is_none());
    // Newer disallowed.
    assert!(select_for(16, &list, &SelectPrefs { allow_newer: false, ..p }).is_none());
}

#[test]
fn selection_respects_architecture() {
    let list = vec![
        install(21, "21.0.5", "Eclipse Adoptium", Arch::X64, JavaSource::Common),
        install(21, "21.0.1", "Eclipse Adoptium", Arch::Arm64, JavaSource::Common),
    ];
    assert_eq!(select_for(21, &list, &prefs(Arch::Arm64)).unwrap().arch, Arch::Arm64);
    let only_arm = vec![install(21, "21.0.1", "Eclipse Adoptium", Arch::Arm64, JavaSource::Common)];
    assert!(select_for(21, &only_arm, &prefs(Arch::X64)).is_none());
}

#[test]
fn compatibility_rules() {
    let p = prefs(Arch::X64);
    let j = |major| install(major, "x", "Eclipse Adoptium", Arch::X64, JavaSource::Common);
    assert_eq!(check_compatibility(21, &j(21), &p), Compatibility::Ok);
    assert_eq!(
        check_compatibility(21, &j(17), &p),
        Compatibility::Blocked(CompatIssue::TooOld { required: 21, actual: 17 })
    );
    assert_eq!(
        check_compatibility(8, &j(17), &SelectPrefs { java8_only: true, ..p.clone() }),
        Compatibility::Blocked(CompatIssue::Java8Only { actual: 17 })
    );
    assert_eq!(
        check_compatibility(8, &j(17), &p),
        Compatibility::Warning(vec![CompatIssue::NewerThanLegacy { actual: 17 }])
    );
    assert_eq!(
        check_compatibility(17, &j(21), &p),
        Compatibility::Warning(vec![CompatIssue::Newer { required: 17, actual: 21 }])
    );
    let x86 = install(8, "1.8.0_431", "Oracle Corporation", Arch::X86, JavaSource::Common);
    assert_eq!(check_compatibility(8, &x86, &p), Compatibility::Warning(vec![CompatIssue::Bits32 { major: 8 }]));
    let issue = CompatIssue::TooOld { required: 21, actual: 17 };
    let msg = issue.message();
    assert_eq!(msg.id, "java-incompatible-major");
    assert_eq!(msg.args.len(), 2);
}

#[test]
fn requirement_helpers() {
    assert_eq!(required_major(None), 8);
    assert_eq!(required_major(Some(21)), 21);
    assert!(requires_java8_only(LoaderKind::Forge, "1.12.2"));
    assert!(requires_java8_only(LoaderKind::Forge, "1.7.10"));
    assert!(!requires_java8_only(LoaderKind::Forge, "1.16.5"));
    assert!(!requires_java8_only(LoaderKind::Fabric, "1.12.2"));
    assert!(!requires_java8_only(LoaderKind::Forge, "26.1"));
}

// ---- Memory and GC presets ----

#[test]
fn memory_flags_and_permgen() {
    assert_eq!(memory_flags(1024, 4096, 21, None), vec!["-Xms1024m", "-Xmx4096m"]);
    assert_eq!(memory_flags(8192, 4096, 17, Some(256)), vec!["-Xms4096m", "-Xmx4096m"]);
    assert_eq!(
        memory_flags(512, 2048, 7, None),
        vec!["-Xms512m", "-Xmx2048m", "-XX:PermSize=128m", "-XX:MaxPermSize=128m"]
    );
}

#[test]
fn memory_recommendation() {
    assert_eq!(recommend_memory(16 * 1024, 0), (1024, 4096));
    assert_eq!(recommend_memory(16 * 1024, 50), (1024, 6144));
    assert_eq!(recommend_memory(16 * 1024, 300), (1024, 8192)); // capped at 50% of RAM
    assert_eq!(recommend_memory(64 * 1024, 300), (1024, 10240));
    assert_eq!(recommend_memory(8 * 1024, 150), (1024, 4096)); // RAM - 4 GB
    assert_eq!(recommend_memory(4 * 1024, 0), (1024, 1024)); // tiny machine
    assert_eq!(recommend_memory(0, 100), (1024, 8192)); // unknown RAM
}

#[test]
fn memory_validation() {
    let kinds = |v: Vec<MemoryIssue>| v.into_iter().map(|i| i.kind).collect::<Vec<_>>();
    assert!(validate_memory(1024, 4096, Some(16384), false).is_empty());
    assert_eq!(kinds(validate_memory(4096, 2048, Some(16384), false)), vec![MemoryIssueKind::MinAboveMax]);
    assert!(matches!(
        kinds(validate_memory(1024, 32768, Some(16384), false))[0],
        MemoryIssueKind::MaxAboveSystemRam { .. }
    ));
    assert!(
        kinds(validate_memory(512, 2048, None, true)).contains(&MemoryIssueKind::Exceeds32BitLimit { limit_mb: 1400 })
    );
    assert!(
        kinds(validate_memory(128, 256, None, false)).contains(&MemoryIssueKind::MaxTooLow { min_allowed_mb: 512 })
    );
}

#[test]
fn system_ram_is_readable() {
    assert!(system_ram_mb().is_some_and(|r| r > 256));
}

#[test]
fn gc_presets_by_version() {
    let g1 = gc_flags(GcPreset::G1, 21, VmKind::HotSpot, 4096);
    assert_eq!(g1.flags[0], "-XX:+UseG1GC");
    let unlock = g1.flags.iter().position(|f| f == "-XX:+UnlockExperimentalVMOptions").unwrap();
    let new_size = g1.flags.iter().position(|f| f.starts_with("-XX:G1NewSizePercent")).unwrap();
    assert!(unlock < new_size);
    assert!(g1.flags.contains(&"-XX:G1HeapRegionSize=8M".to_owned()));
    assert!(!g1.flags.iter().any(|f| f.contains("AlwaysPreTouch") || f.contains("aikar")));
    let big = gc_flags(GcPreset::G1, 21, VmKind::HotSpot, 16384);
    assert!(big.flags.contains(&"-XX:G1HeapRegionSize=16M".to_owned()));
    assert!(big.notes.contains(&GcNote::LargeHeapPreferZgc));

    assert_eq!(
        gc_flags(GcPreset::ZgcGenerational, 21, VmKind::HotSpot, 8192).flags,
        vec!["-XX:+UseZGC", "-XX:+ZGenerational"]
    );
    assert_eq!(
        gc_flags(GcPreset::ZgcGenerational, 22, VmKind::HotSpot, 8192).flags,
        vec!["-XX:+UseZGC", "-XX:+ZGenerational"]
    );
    assert_eq!(gc_flags(GcPreset::ZgcGenerational, 23, VmKind::HotSpot, 8192).flags, vec!["-XX:+UseZGC"]);
    assert_eq!(gc_flags(GcPreset::ZgcGenerational, 25, VmKind::HotSpot, 8192).flags, vec!["-XX:+UseZGC"]);
    let z17 = gc_flags(GcPreset::ZgcGenerational, 17, VmKind::HotSpot, 8192);
    assert_eq!(
        (z17.flags.clone(), z17.notes.clone()),
        (vec!["-XX:+UseZGC".to_owned()], vec![GcNote::ZgcNonGenerational { major: 17 }])
    );
    let z8 = gc_flags(GcPreset::ZgcGenerational, 8, VmKind::HotSpot, 4096);
    assert_eq!(z8.flags[0], "-XX:+UseG1GC");
    assert_eq!(z8.notes, vec![GcNote::ZgcUnavailable { major: 8 }]);

    assert_eq!(gc_flags(GcPreset::Shenandoah, 17, VmKind::HotSpot, 4096).flags, vec!["-XX:+UseShenandoahGC"]);
    assert_eq!(
        gc_flags(GcPreset::Shenandoah, 25, VmKind::HotSpot, 4096).flags,
        vec!["-XX:+UseShenandoahGC", "-XX:ShenandoahGCMode=generational"]
    );
    assert_eq!(
        gc_flags(GcPreset::Shenandoah, 8, VmKind::HotSpot, 4096).notes,
        vec![GcNote::ShenandoahUnavailable { major: 8 }]
    );

    assert!(gc_flags(GcPreset::Custom, 21, VmKind::HotSpot, 4096).flags.is_empty());
    let j9 = gc_flags(GcPreset::G1, 21, VmKind::OpenJ9, 4096);
    assert!(j9.flags.is_empty());
    assert_eq!(j9.notes, vec![GcNote::NotHotSpot]);
}

// ---- Localization resources ----

fn ftl_ids(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with(' ') && l.contains(" = "))
        .map(|l| l.split(" = ").next().unwrap_or("").trim().to_owned())
        .collect()
}

#[test]
fn locales_have_the_same_ids() {
    let en = ftl_ids(FTL_EN_US);
    let pt = ftl_ids(FTL_PT_BR);
    assert_eq!(en, pt);
    assert!(en.iter().all(|id| id.starts_with("java-")));
}

#[test]
fn every_emitted_message_exists() {
    let en = ftl_ids(FTL_EN_US);
    let mut ids: Vec<String> = Vec::new();
    for s in [
        JavaSource::Managed,
        JavaSource::Registry,
        JavaSource::JavaHome,
        JavaSource::Common,
        JavaSource::User,
        JavaSource::Path,
    ] {
        ids.push(s.message().id);
    }
    for i in [
        CompatIssue::ArchUnsupported { java_arch: Arch::X64, os_arch: Arch::Arm32 },
        CompatIssue::TooOld { required: 1, actual: 1 },
        CompatIssue::Java8Only { actual: 1 },
        CompatIssue::NewerThanLegacy { actual: 1 },
        CompatIssue::Newer { required: 1, actual: 1 },
        CompatIssue::Emulated { major: 1, java_arch: Arch::X64 },
        CompatIssue::Bits32 { major: 1 },
    ] {
        ids.push(i.message().id);
    }
    ids.push(no_java_message(21).id);
    for k in [
        MemoryIssueKind::MaxTooLow { min_allowed_mb: 1 },
        MemoryIssueKind::MinAboveMax,
        MemoryIssueKind::MaxAboveSystemRam { max_mb: 1, ram_mb: 1 },
        MemoryIssueKind::LittleRamLeft { max_mb: 1, recommended_mb: 1 },
        MemoryIssueKind::Exceeds32BitLimit { limit_mb: 1 },
        MemoryIssueKind::VeryLargeHeap,
    ] {
        ids.push(MemoryIssue { severity: Severity::Error, kind: k }.message().id);
    }
    for n in [
        GcNote::NotHotSpot,
        GcNote::ZgcNonGenerational { major: 1 },
        GcNote::ZgcUnavailable { major: 1 },
        GcNote::ShenandoahUnavailable { major: 1 },
        GcNote::ShenandoahOracle,
        GcNote::LargeHeapPreferZgc,
    ] {
        ids.push(n.message().id);
    }
    use FlagProblem as P;
    for p in [
        P::NotAnOption,
        P::Unrecognized,
        P::NeedsUnlockExperimental,
        P::NeedsUnlockDiagnostic,
        P::InvalidValue,
        P::InvalidMaxHeap,
        P::InvalidInitialHeap,
        P::InitialHeapAboveMax,
        P::MultipleCollectors,
        P::NotSupported,
        P::Removed,
        P::Deprecated,
        P::JvmFailed,
    ] {
        ids.push(
            InvalidFlag {
                flag: String::new(),
                arg_index: None,
                line: String::new(),
                problem: p,
                severity: Severity::Error,
            }
            .message()
            .id,
        );
    }
    use RemovalReason as R;
    for r in [
        R::RunsCommands,
        R::LoadsAgent,
        R::AltersBootClasses,
        R::AltersInternalPaths,
        R::ReadsFlagsFromFile,
        R::HidesErrors,
        R::OverridesClasspath,
        R::NativePathOutsideInstance,
    ] {
        ids.push(RemovedArg { arg: String::new(), reason: r }.message().id);
    }
    for k in [ConflictKind::MemoryFlags, ConflictKind::MultipleCollectors, ConflictKind::CollectorWithPreset] {
        ids.push(FlagConflict { args: vec![], kind: k }.message().id);
    }
    for e in [
        JavaError::Timeout { path: PathBuf::new(), secs: 5 },
        JavaError::BadOutput { path: PathBuf::new(), reason: String::new() },
        JavaError::UnsafePath(String::new()),
        JavaError::NoRuntime { major: 8, platform: String::new() },
        JavaError::Cancelled,
        JavaError::Io { path: PathBuf::new(), source: std::io::Error::other("x") },
    ] {
        ids.push(e.message().id);
    }
    for id in ids {
        assert!(en.contains(&id), "missing Fluent id {id}");
    }
}
