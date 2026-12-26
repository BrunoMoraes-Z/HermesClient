//! Step 1 of the pipeline: resolve, download, verify and extract (docs/01 §6).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hermes_core::instance::InstanceConfig;
use hermes_core::sandbox::{NetworkPolicy, SandboxProfile};
use hermes_core::{InstanceId, LoaderKind, LogFormat, ProgressSink, SandboxPolicy, Stage};
use hermes_instance::{InstanceLock, InstanceRepo};
use hermes_java::{gc_flags, memory_flags, requires_java8_only, sanitize_jvm_args};
use hermes_meta::{Argument, CachePolicy, Features, RuleContext, VersionJson, required_java_major, resolve_libraries};
use tokio_util::sync::CancellationToken;

use crate::LaunchContext;
use crate::account::Credentials;
use crate::error::{LaunchError, LaunchWarning, Result};
use crate::files::ensure_game_files;
use crate::java::select_java;
use crate::loader::{LoaderInstallRequest, unsupported};
use crate::natives::extract_natives;
use crate::plan::{InstanceLayout, PreparedLaunch, QuickPlay};

/// What to launch and as whom.
#[derive(Debug, Clone)]
pub struct LaunchRequest {
    pub instance: InstanceId,
    pub credentials: Credentials,
    /// Overrides the instance's `launch.auto_join_server`.
    pub quick_play: Option<QuickPlay>,
    /// Overrides the policy derived from the instance's sandbox profile.
    pub policy: Option<SandboxPolicy>,
}

impl LaunchRequest {
    pub fn new(instance: InstanceId, credentials: Credentials) -> Self {
        Self { instance, credentials, quick_play: None, policy: None }
    }
}

/// Does any `arguments.game` rule of `v` test feature `name`?
fn supports_feature(v: &VersionJson, name: &str) -> bool {
    v.arguments.as_ref().is_some_and(|a| {
        a.game.iter().any(|arg| match arg {
            Argument::Conditional { rules, .. } => {
                rules.iter().any(|r| r.features.as_ref().is_some_and(|f| f.contains_key(name)))
            }
            Argument::Plain(_) => false,
        })
    })
}

fn required_major(v: &VersionJson, cfg: &InstanceConfig, java8_only: bool) -> u32 {
    if java8_only { 8 } else { cfg.java.major.unwrap_or_else(|| required_java_major(v)) }
}

fn component(v: &VersionJson, cfg: &InstanceConfig) -> Option<String> {
    if cfg.java.major.is_some() { None } else { v.java_version.as_ref().and_then(|j| j.component.clone()) }
}

/// JVM arguments the launcher must provide for the legacy format (docs/01 §6.10).
fn legacy_jvm_defaults() -> Vec<String> {
    [
        "-Djava.library.path=${natives_directory}",
        "-Dminecraft.launcher.brand=${launcher_name}",
        "-Dminecraft.launcher.version=${launcher_version}",
        "-cp",
        "${classpath}",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// JVM flag that works around LWJGL 2's OpenAL context bug (see [`uses_lwjgl2`]).
///
/// LWJGL 2 (every 2.x, used by Minecraft 1.0–1.12.2) builds the `alcCreateContext` attribute
/// list in `ALCcontext.createAttributeList` with seven `put` calls and never `flip`s the buffer;
/// `ALC10.alcCreateContext` then passes `MemoryUtil.getAddress(buffer)` = base + position, i.e. a
/// pointer just **past the end** of the 28-byte direct buffer. OpenAL Soft walks that "list"
/// until it meets a zero key, reading whatever the C heap holds after the allocation; when that
/// memory is non-zero up to an unmapped page the game dies with `EXCEPTION_ACCESS_VIOLATION` in
/// `OpenAL64.dll` (`alcCreateContext`, thread "Thread-3", during `SoundSystem` start-up).
///
/// With page-aligned direct memory the JDK allocates `capacity + page size` bytes, zeroes all of
/// them and aligns the buffer start inside the block, so at least 16 zeroed bytes (malloc
/// alignment) always follow the buffer: OpenAL reads a zero key first and uses its defaults (which is what the game gets
/// in every run that does not crash). Honoured since Java 7 (`VM.isDirectMemoryPageAligned`).
/// Cost: one extra page per direct buffer, negligible for LWJGL 2-era games.
pub(crate) const LWJGL2_OPENAL_WORKAROUND: &str = "-Dsun.nio.PageAlignDirectMemory=true";

/// Is LWJGL 2 (`org.lwjgl.lwjgl:lwjgl:2.*`) among the libraries? LWJGL 3 uses the `org.lwjgl` group.
pub(crate) fn uses_lwjgl2<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    names.into_iter().any(|name| {
        let mut parts = name.split(':');
        matches!(
            (parts.next(), parts.next(), parts.next()),
            (Some("org.lwjgl.lwjgl"), Some("lwjgl"), Some(version)) if version.starts_with("2.")
        )
    })
}

/// `(targets, subdirs)` relative to the natives root, from the raw JVM args:
/// targets = where native libraries must be extracted (`java.library.path`,
/// LWJGL extract path); subdirs = every `${natives_directory}/X` mentioned.
fn natives_dirs(raw_jvm: &[String]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    const P: &str = "${natives_directory}";
    let rel = |s: &str| -> Option<PathBuf> {
        let i = s.find(P)?;
        let tail = s[i + P.len()..].trim_start_matches(['/', '\\']);
        let tail = tail.split([';', ':', ' ']).next().unwrap_or("");
        let ok = !tail.is_empty() && tail.split(['/', '\\']).all(|c| !c.is_empty() && c != "." && c != "..");
        ok.then(|| PathBuf::from(tail))
    };
    let mut targets = Vec::new();
    let mut subdirs = Vec::new();
    for a in raw_jvm {
        let Some(r) = rel(a) else { continue };
        let is_target =
            ["-Djava.library.path=", "-Dorg.lwjgl.system.SharedLibraryExtractPath=", "-Dorg.lwjgl.librarypath="]
                .iter()
                .any(|p| a.starts_with(p));
        if is_target && !targets.contains(&r) {
            targets.push(r.clone());
        }
        if !subdirs.contains(&r) {
            subdirs.push(r);
        }
    }
    (targets, subdirs)
}

/// Subfolder of the natives root where the game itself may unpack native libraries at run time.
pub(crate) const RUNTIME_NATIVES_DIR: &str = "runtime";

/// System properties naming a folder where libraries unpack their own natives at run time:
/// JNA (`Native.extractFromResourcePath`, used by SDL/hidapi bindings, OSHI, Discord RPC...),
/// LWJGL 3's `SharedLibraryLoader` (LWJGL modules a mod bundles that we did not pre-extract)
/// and Netty's native transports.
pub(crate) const RUNTIME_EXTRACT_PROPERTIES: &[&str] =
    &["jna.tmpdir", "org.lwjgl.system.SharedLibraryExtractPath", "io.netty.native.workdir"];

/// Redirects the run-time extraction folders away from the read-only natives root.
///
/// Mojang's 1.19+ arguments set [`RUNTIME_EXTRACT_PROPERTIES`] to `${natives_directory}` itself,
/// which the sandbox keeps read-only (the launcher's DLLs must not be replaceable), so every
/// run-time extraction failed there (`Failed to create temporary file for SDL3 library`). Those
/// arguments are dropped; [`PreparedLaunch::build_plan`](crate::plan::PreparedLaunch::build_plan)
/// then points every property not set to a natives subfolder (26.x: `${natives_directory}/jna`,
/// already writable) at [`RUNTIME_NATIVES_DIR`]. Returns the properties left for the plan to set.
fn redirect_runtime_extraction(raw_jvm: &mut Vec<String>) -> Vec<&'static str> {
    const ROOT: &str = "${natives_directory}";
    let root_value = |v: &str| matches!(v.strip_prefix(ROOT), Some("" | "/" | "\\"));
    raw_jvm.retain(|a| {
        !RUNTIME_EXTRACT_PROPERTIES.iter().any(|p| {
            a.strip_prefix("-D")
                .and_then(|a| a.strip_prefix(p))
                .and_then(|a| a.strip_prefix('='))
                .is_some_and(root_value)
        })
    });
    RUNTIME_EXTRACT_PROPERTIES
        .iter()
        .copied()
        .filter(|p| {
            !raw_jvm
                .iter()
                .any(|a| a.strip_prefix("-D").and_then(|a| a.strip_prefix(p)).is_some_and(|a| a.starts_with('=')))
        })
        .collect()
}

/// Resolves and prepares everything for a launch (see the crate docs). Holds
/// the instance lock from here until the session ends.
pub async fn prepare(
    ctx: &LaunchContext,
    req: LaunchRequest,
    progress: Arc<dyn ProgressSink>,
    cancel: &CancellationToken,
) -> Result<PreparedLaunch> {
    progress.stage(Stage::ResolvingVersion);
    let repo = InstanceRepo::new(ctx.dirs.clone());
    let instance = repo.load(&req.instance)?;
    let lock = InstanceLock::acquire(&instance.dir)?;
    let layout = InstanceLayout::new(&instance.dir);
    layout.create_all()?;
    let cfg = instance.config.clone();
    let game = cfg.game.version.clone();
    let kind = cfg.loader.kind;
    let mut warnings = Vec::new();

    let vanilla = ctx.meta.version_json_by_id(&game, CachePolicy::Normal).await?;
    crate::check_cancelled(cancel)?;
    let java8_only = requires_java8_only(kind, &game);
    // A plain value, not a closure borrowing `cfg`: borrows held across `.await` make the
    // future's `Send` impl not general enough for `tokio::spawn`.
    let configured_loader = cfg.loader.version.clone().filter(|v| !v.is_empty());
    let loader_version = move || configured_loader.clone().ok_or(LaunchError::LoaderVersionMissing { kind });
    let (merged, early_java) = match kind {
        LoaderKind::Vanilla => (vanilla.clone(), None),
        LoaderKind::Fabric | LoaderKind::Quilt => {
            let v = loader_version()?;
            let profile = crate::send_boxed(ctx.meta.loader_profile(kind, &game, &v)).await?;
            (crate::send_boxed(ctx.meta.resolve(profile)).await?, None)
        }
        // Forge ≤ 1.5.2 is a jar mod applied over vanilla after the files are ready (`crate::legacy`).
        LoaderKind::Forge if crate::legacy::is_jar_mod_forge(kind, &game) => (vanilla.clone(), None),
        LoaderKind::Forge | LoaderKind::NeoForge => {
            let installer = ctx.loader_installer.clone().ok_or_else(|| unsupported(kind))?;
            let v = loader_version()?;
            let required = required_major(&vanilla, &cfg, java8_only);
            let java = select_java(
                ctx,
                &cfg.java,
                required,
                component(&vanilla, &cfg),
                java8_only,
                &progress,
                cancel,
                &mut warnings,
            )
            .await?;
            progress.stage(Stage::InstallingLoader);
            let r = LoaderInstallRequest {
                kind,
                game_version: game.clone(),
                loader_version: v,
                vanilla: vanilla.clone(),
                minecraft_jar: ctx.dirs.versions().join(&game).join(format!("{game}.jar")),
                java: java.path.clone(),
            };
            let profile = installer.install(&r, progress.clone(), cancel).await.map_err(LaunchError::normalize)?;
            (crate::send_boxed(ctx.meta.resolve(profile)).await?, Some(java))
        }
    };
    crate::check_cancelled(cancel)?;
    let main_class = merged.main_class.clone().filter(|m| !m.trim().is_empty()).ok_or_else(|| {
        LaunchError::InvalidVersion { version: merged.id.clone(), detail: "missing mainClass".into() }
    })?;

    // ---- Java
    let required = required_major(&merged, &cfg, java8_only);
    let java = match early_java {
        Some(j) if j.major >= required => j,
        _ => {
            select_java(
                ctx,
                &cfg.java,
                required,
                component(&merged, &cfg),
                java8_only,
                &progress,
                cancel,
                &mut warnings,
            )
            .await?
        }
    };
    // A system JDK 24+ outside the data root is not refused here: when sandboxed, `launch`
    // exposes its home through a second virtual drive (and checks it with a preflight).
    let mut policy = req.policy.clone().unwrap_or_else(|| cfg.sandbox.resolve());
    if policy.network == NetworkPolicy::ServerList
        && policy.profile != SandboxProfile::Off
        && !hermes_sandbox::SERVER_LIST_SUPPORTED
    {
        // Strict's "only listed servers" needs WFP (phase F4). Block the network instead of
        // failing the launch: stricter than asked, never looser.
        policy.network = NetworkPolicy::Blocked;
        warnings.push(LaunchWarning::ServerListUnavailable);
    }

    // ---- arguments (rules evaluated with the session features)
    let quick_play = req
        .quick_play
        .clone()
        .or_else(|| cfg.launch.auto_join_server.clone().filter(|s| !s.trim().is_empty()).map(QuickPlay::Multiplayer));
    let quick_play_native = match &quick_play {
        Some(QuickPlay::Singleplayer(_)) => supports_feature(&merged, "is_quick_play_singleplayer"),
        Some(QuickPlay::Multiplayer(_)) => supports_feature(&merged, "is_quick_play_multiplayer"),
        Some(QuickPlay::Realms(_)) => supports_feature(&merged, "is_quick_play_realms"),
        None => false,
    };
    let features = Features {
        has_custom_resolution: true,
        is_quick_play_singleplayer: quick_play_native && matches!(quick_play, Some(QuickPlay::Singleplayer(_))),
        is_quick_play_multiplayer: quick_play_native && matches!(quick_play, Some(QuickPlay::Multiplayer(_))),
        is_quick_play_realms: quick_play_native && matches!(quick_play, Some(QuickPlay::Realms(_))),
        ..Features::default()
    };
    let rules = RuleContext::current().with_features(features);
    let raw_game = merged.game_arguments(&rules);
    let mut raw_jvm = merged.jvm_arguments(&rules);
    let legacy_arguments = merged.arguments.is_none();
    if !merged.provides_jvm_arguments() {
        let mut v = legacy_jvm_defaults();
        v.append(&mut raw_jvm);
        raw_jvm = v;
    }

    // ---- files
    let libs = resolve_libraries(&merged, &RuleContext::current())?;
    let mut files = crate::send_boxed(ensure_game_files(
        ctx,
        &merged,
        &game,
        &libs,
        &layout.game_dir,
        &progress,
        cancel,
        &mut warnings,
    ))
    .await?;
    crate::plan::ensure_skins_cache(&ctx.dirs)?;
    // Jar mods / Forge ≤ 1.5.2 / FML runtime files: the patched jar replaces the vanilla one.
    if let Some(l) = crate::send_boxed(crate::legacy::prepare_legacy(
        ctx,
        &cfg,
        &instance.dir,
        &layout.game_dir,
        &files.client_jar,
        &progress,
        cancel,
    ))
    .await?
    {
        files.client_jar = l.client_jar;
    }
    // Pre-1.6: launcher-owned agent for the retired skin/cape/resource/session services, and the
    // applet-style launch for ModLoader jars (`crate::legacy::fixes`).
    let legacy_launch = crate::send_boxed(crate::legacy::legacy_launch_adjustments(
        ctx,
        &cfg,
        files.asset_layout,
        &main_class,
        &files.client_jar,
        &req.credentials,
        &policy,
        &layout.launch,
    ))
    .await?;
    raw_jvm.extend(legacy_launch.jvm_args.iter().cloned());
    crate::check_cancelled(cancel)?;

    // ---- natives
    progress.stage(Stage::ExtractingNatives);
    let runtime_extract_properties = redirect_runtime_extraction(&mut raw_jvm);
    let (targets, mut subdirs) = natives_dirs(&raw_jvm);
    if !runtime_extract_properties.is_empty() && !subdirs.iter().any(|d| d == Path::new(RUNTIME_NATIVES_DIR)) {
        subdirs.push(PathBuf::from(RUNTIME_NATIVES_DIR));
    }
    // 26.x: Mojang's `NativeLibrariesBootstrap` creates and checks `natives/<kind>/<version>`
    // itself, so the per-kind subfolders (never the root) are writable for the game.
    let natives_rw: Vec<PathBuf> = subdirs.iter().map(|d| layout.natives.join(d)).collect();
    let natives = {
        let (libs, lib_dir, root) = (libs.clone(), ctx.dirs.libraries(), layout.natives.clone());
        tokio::task::spawn_blocking(move || extract_natives(&libs, &lib_dir, &root, &targets, &subdirs))
            .await
            .map_err(|e| LaunchError::Io { path: layout.natives.clone(), source: std::io::Error::other(e) })??
    };
    tracing::debug!(count = natives.files.len(), jna = natives.jna_dispatch, "natives extracted");

    let lwjgl_library_path = if raw_jvm.iter().any(|a| a.starts_with("-Dorg.lwjgl.librarypath=")) {
        None
    } else {
        let extract = raw_jvm.iter().find(|a| a.starts_with("-Dorg.lwjgl.system.SharedLibraryExtractPath=")).cloned();
        let (t, _) = natives_dirs(&extract.into_iter().collect::<Vec<_>>());
        Some(t.first().map_or_else(|| layout.natives.clone(), |r| layout.natives.join(r)))
    };

    // ---- classpath
    let mut classpath: Vec<PathBuf> = Vec::new();
    // Native-only jars (`natives-*`) were extracted above and stay off the classpath: with them
    // on it, LWJGL 3 extracts its DLLs itself (Low-labelled inside the AppContainer, so the
    // IMAGE_LOAD_NO_LOW_LABEL mitigation refuses them) instead of loading ours from
    // `org.lwjgl.librarypath`/`java.library.path`.
    for l in libs.iter().filter(|l| l.on_classpath && !l.is_native) {
        let p = ctx.dirs.libraries().join(&l.path);
        if !classpath.contains(&p) {
            classpath.push(p);
        }
    }
    // Modern Forge/NeoForge (BootstrapLauncher/ModLauncher) load the patched game from their own
    // libraries; the vanilla jar on the classpath becomes a second module exporting the same
    // packages ("Module minecraft contains package net.minecraft.server"). LaunchWrapper-era
    // Forge (≤ 1.12.2) still needs it.
    let modern_forge =
        matches!(kind, LoaderKind::Forge | LoaderKind::NeoForge) && main_class != "net.minecraft.launchwrapper.Launch";
    if !modern_forge && !classpath.contains(&files.client_jar) {
        classpath.push(files.client_jar.clone());
    }
    classpath.extend(legacy_launch.classpath.iter().cloned());
    let main_class = legacy_launch.main_class.clone().unwrap_or(main_class);

    // ---- JVM flags
    let max = cfg.java.max_memory_mb.unwrap_or(ctx.java_defaults.max_memory_mb);
    let min = cfg.java.min_memory_mb.unwrap_or(ctx.java_defaults.min_memory_mb);
    let mut base_jvm = memory_flags(min, max, java.major, None);
    base_jvm.extend(gc_flags(cfg.java.gc.unwrap_or(ctx.java_defaults.gc), java.major, java.vm, max).flags);
    if uses_lwjgl2(libs.iter().map(|l| l.name.as_str())) {
        // Intermittent OpenAL64.dll crash at sound start-up (see the constant's docs).
        base_jvm.push(LWJGL2_OPENAL_WORKAROUND.to_owned());
    }
    let extra: Vec<String> = ctx.java_defaults.extra_jvm_args.iter().chain(&cfg.java.extra_jvm_args).cloned().collect();
    let sanitized = sanitize_jvm_args(&extra, &instance.dir);
    warnings.extend(sanitized.removed.into_iter().map(LaunchWarning::JvmArgRemoved));

    let log_format = if files.log_config.is_some() { LogFormat::Log4jXml } else { LogFormat::PlainText };
    progress.stage(Stage::Launching);
    let appdata_override = crate::legacy::appdata_override(files.asset_layout, &layout.dir, &layout.game_dir);
    Ok(PreparedLaunch {
        layout,
        lock: Some(lock),
        dirs: ctx.dirs.clone(),
        java,
        version_id: merged.id.clone(),
        game_version: game,
        version_type: merged.version_type().as_str().to_owned(),
        main_class,
        raw_jvm,
        raw_game,
        base_jvm,
        extra_jvm: sanitized.kept,
        extra_game: cfg.launch.extra_game_args.clone(),
        classpath,
        files,
        credentials: req.credentials,
        window: cfg.window.clone(),
        legacy_arguments,
        quick_play,
        quick_play_native,
        jna_boot_path: natives.jna_dispatch,
        lwjgl_library_path,
        natives_writable: natives_rw,
        runtime_extract_properties,
        user_env: cfg.launch.env.clone(),
        appdata_override,
        policy,
        log_format,
        warnings,
        instance,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natives_dirs_from_26x_args() {
        let raw: Vec<String> = [
            "-Djava.library.path=${natives_directory}/java",
            "-Djna.tmpdir=${natives_directory}/jna",
            "-Dorg.lwjgl.system.SharedLibraryExtractPath=${natives_directory}/lwjgl",
            "-Dio.netty.native.workdir=${natives_directory}/netty",
            "-Dbad=${natives_directory}/../x",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (t, s) = natives_dirs(&raw);
        assert_eq!(t, vec![PathBuf::from("java"), PathBuf::from("lwjgl")]);
        assert_eq!(s, ["java", "jna", "lwjgl", "netty"].map(PathBuf::from).to_vec());
        let (t, s) = natives_dirs(&["-Djava.library.path=${natives_directory}".to_string()]);
        assert!(t.is_empty() && s.is_empty());
    }

    #[test]
    fn runtime_extraction_leaves_the_read_only_natives_root() {
        let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // 1.19-1.21: all three at the natives root (read-only in the sandbox): dropped.
        let mut raw = strings(&[
            "-Djava.library.path=${natives_directory}",
            "-Djna.tmpdir=${natives_directory}",
            "-Dorg.lwjgl.system.SharedLibraryExtractPath=${natives_directory}",
            "-Dio.netty.native.workdir=${natives_directory}/",
            "-cp",
        ]);
        assert_eq!(redirect_runtime_extraction(&mut raw), RUNTIME_EXTRACT_PROPERTIES);
        assert_eq!(raw, strings(&["-Djava.library.path=${natives_directory}", "-cp"]));
        // 26.x: per-kind subfolders are writable already and stay.
        let mut raw = strings(&[
            "-Djna.tmpdir=${natives_directory}/jna",
            "-Dorg.lwjgl.system.SharedLibraryExtractPath=${natives_directory}/lwjgl",
            "-Dio.netty.native.workdir=${natives_directory}/netty",
        ]);
        let before = raw.clone();
        assert!(redirect_runtime_extraction(&mut raw).is_empty());
        assert_eq!(raw, before);
        // Legacy / pre-1.19 versions set none of them; a prefix-sharing property is not one.
        let mut raw =
            strings(&["-Djna.tmpdirx=${natives_directory}", "-Dio.netty.native.workdir=${natives_directory}/netty"]);
        assert_eq!(redirect_runtime_extraction(&mut raw), ["jna.tmpdir", "org.lwjgl.system.SharedLibraryExtractPath"]);
        assert_eq!(raw.len(), 2);
    }

    #[test]
    fn lwjgl2_detection() {
        // 1.12.2, 1.7.10/1.8.9 and pre-1.6 (MultiMC packs too).
        for v in ["2.9.4-nightly-20150209", "2.9.1", "2.9.0", "2.9.1-nightly-20131120"] {
            let name = format!("org.lwjgl.lwjgl:lwjgl:{v}");
            assert!(uses_lwjgl2(["com.mojang:patchy:1.3.9", name.as_str()]), "{name}");
        }
        // LWJGL 3 (1.13+), LWJGL 2 natives/util alone, malformed names.
        assert!(!uses_lwjgl2(["org.lwjgl:lwjgl:3.3.3", "org.lwjgl:lwjgl-openal:3.3.3:natives-windows"]));
        assert!(!uses_lwjgl2(["org.lwjgl.lwjgl:lwjgl_util:2.9.4-nightly-20150209"]));
        assert!(!uses_lwjgl2(["org.lwjgl.lwjgl:lwjgl", "org.lwjgl.lwjgl:lwjgl:3.0.0", ""]));
    }

    #[test]
    fn quick_play_feature_detection() {
        let v = VersionJson::parse(
            br#"{"id":"x","arguments":{"game":[{"rules":[{"action":"allow","features":{"is_quick_play_multiplayer":true}}],"value":["--quickPlayMultiplayer","${quickPlayMultiplayer}"]}],"jvm":[]}}"#,
        )
        .unwrap();
        assert!(supports_feature(&v, "is_quick_play_multiplayer"));
        assert!(!supports_feature(&v, "is_quick_play_realms"));
    }
}
