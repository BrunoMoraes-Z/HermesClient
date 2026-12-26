//! [`PreparedLaunch`] (everything resolved and on disk) and the construction of
//! the immutable `LaunchPlan` (docs/01 §6.8–6.11).
//!
//! The plan is built at launch time through a path mapper, because with the
//! sandbox every path must be expressed on the virtual drive (`Z:\...`) whose
//! letter is only known once the drive is acquired.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hermes_core::instance::WindowSettings;
use hermes_core::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent, SandboxPolicy};
use hermes_instance::{InstanceLock, LoadedInstance};
use hermes_sandbox::DriveMapping;
use hermes_store::DataDirs;

use crate::account::Credentials;
use crate::args::{Substitutions, classpath_argfile, classpath_option_index, drop_empty_options, split_server};
use crate::error::{LaunchError, LaunchWarning, Result};
use crate::files::GameFiles;
use crate::java::SelectedJava;

/// `${launcher_name}`.
pub const LAUNCHER_NAME: &str = "hermes-client";
/// `${launcher_version}`.
pub const LAUNCHER_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Conservative command-line budget (Windows limit is 32 767 UTF-16 units).
const COMMAND_LINE_BUDGET: usize = 30_000;

/// Join the server/world on start (auto-join / Quick Play).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickPlay {
    /// World folder name under `saves/`.
    Singleplayer(String),
    /// `host[:port]`.
    Multiplayer(String),
    /// Realm id.
    Realms(String),
}

/// Folders of an instance used by a launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceLayout {
    pub dir: PathBuf,
    /// `.minecraft` (gameDir, read-write).
    pub game_dir: PathBuf,
    /// Extracted natives (recreated per launch, read-only for the game).
    pub natives: PathBuf,
    /// `user.home`, `APPDATA`, `LOCALAPPDATA` (read-write).
    pub home: PathBuf,
    /// `java.io.tmpdir`, `TEMP` (read-write).
    pub tmp: PathBuf,
    /// Launcher-written files read by the JVM (classpath `@argfile`), read-only.
    pub launch: PathBuf,
    /// Launcher logs of this instance (`launch-<time>.log`).
    pub logs: PathBuf,
    /// Hermes bookkeeping (ACL ledger).
    pub hermes: PathBuf,
}

impl InstanceLayout {
    pub fn new(instance_dir: &Path) -> Self {
        Self {
            dir: instance_dir.to_path_buf(),
            game_dir: instance_dir.join(hermes_instance::repo::GAME_DIR),
            natives: instance_dir.join("natives"),
            home: instance_dir.join("home"),
            tmp: instance_dir.join("tmp"),
            launch: instance_dir.join("launch"),
            logs: instance_dir.join("logs"),
            hermes: instance_dir.join(".hermes"),
        }
    }

    pub fn create_all(&self) -> Result<()> {
        for d in [&self.game_dir, &self.home, &self.tmp, &self.launch, &self.logs, &self.hermes] {
            std::fs::create_dir_all(d).map_err(crate::error::io_err(d))?;
        }
        for d in [self.home.join("AppData").join("Roaming"), self.home.join("AppData").join("Local")] {
            std::fs::create_dir_all(&d).map_err(crate::error::io_err(&d))?;
        }
        Ok(())
    }

    /// ACL ledger of this instance's AppContainer grants.
    pub fn acl_ledger(&self) -> PathBuf {
        self.hermes.join("acl-ledger.json")
    }
}

/// Skin and cape cache of the game (`<assetsDir>/skins`), shared by every instance.
fn skins_cache_dir(dirs: &DataDirs) -> PathBuf {
    dirs.assets().join("skins")
}

/// Creates the skin cache: a grant needs an existing folder, and the game cannot create it
/// inside the read-only `assets`.
///
/// A link in its place is removed first. The sandboxed game may write this folder, so a link
/// there must never decide which host folder receives the next read-write grant.
pub(crate) fn ensure_skins_cache(dirs: &DataDirs) -> Result<()> {
    let dir = skins_cache_dir(dirs);
    if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
        // Removes the link itself, never its target.
        std::fs::remove_dir(&dir).or_else(|_| std::fs::remove_file(&dir)).map_err(crate::error::io_err(&dir))?;
    }
    std::fs::create_dir_all(&dir).map_err(crate::error::io_err(&dir))
}

/// Everything resolved, downloaded and extracted; ready for [`crate::launch`].
/// Holds the instance lock (released when the session ends or this is dropped).
#[derive(Debug)]
pub struct PreparedLaunch {
    pub(crate) instance: LoadedInstance,
    pub(crate) lock: Option<InstanceLock>,
    pub(crate) dirs: DataDirs,
    pub(crate) layout: InstanceLayout,
    pub java: SelectedJava,
    /// Resolved version id (`1.21.1`, `fabric-loader-0.16.10-1.21.1`).
    pub version_id: String,
    /// Vanilla id.
    pub game_version: String,
    pub version_type: String,
    pub main_class: String,
    pub(crate) raw_jvm: Vec<String>,
    pub(crate) raw_game: Vec<String>,
    /// Memory and GC flags (no paths).
    pub(crate) base_jvm: Vec<String>,
    /// Sanitized instance JVM args.
    pub(crate) extra_jvm: Vec<String>,
    pub(crate) extra_game: Vec<String>,
    pub(crate) classpath: Vec<PathBuf>,
    pub(crate) files: GameFiles,
    pub(crate) credentials: Credentials,
    pub(crate) window: WindowSettings,
    pub(crate) legacy_arguments: bool,
    pub(crate) quick_play: Option<QuickPlay>,
    /// Quick Play is passed through the version's `arguments` features.
    pub(crate) quick_play_native: bool,
    pub(crate) jna_boot_path: bool,
    /// Folder with the pre-extracted LWJGL natives (`org.lwjgl.librarypath`); `None` when the
    /// JVM arguments already set it.
    pub(crate) lwjgl_library_path: Option<PathBuf>,
    /// Natives subfolders the game may write (26.x per-kind folders).
    pub(crate) natives_writable: Vec<PathBuf>,
    /// Run-time native extraction properties (`jna.tmpdir`, ...) the version does not point at a
    /// writable natives subfolder; set to `natives/runtime` (see `prepare::redirect_runtime_extraction`).
    pub(crate) runtime_extract_properties: Vec<&'static str>,
    pub(crate) user_env: BTreeMap<String, String>,
    /// Legacy (≤ 1.5.2) Windows: `APPDATA` pointing at the instance folder, so that the game's
    /// and FML's own `%APPDATA%\.minecraft` is the instance's game directory.
    pub(crate) appdata_override: Option<PathBuf>,
    pub policy: SandboxPolicy,
    pub log_format: LogFormat,
    pub warnings: Vec<LaunchWarning>,
}

/// Output of [`PreparedLaunch::build_plan`].
#[derive(Debug, Clone)]
pub struct BuiltPlan {
    pub plan: LaunchPlan,
    /// `(host path, contents)` of the classpath `@argfile` to write before spawning.
    pub argfile: Option<(PathBuf, String)>,
    pub unknown_placeholders: Vec<String>,
}

fn path_str(p: &Path) -> String {
    p.display().to_string()
}

fn separator() -> &'static str {
    if cfg!(windows) { ";" } else { ":" }
}

/// Length estimate of the Windows command line (quotes + escapes slack).
fn command_line_len(java: &Path, args: impl Iterator<Item = usize>) -> usize {
    java.as_os_str().len() + 3 + args.map(|l| l + 3).sum::<usize>()
}

impl PreparedLaunch {
    pub fn instance(&self) -> &LoadedInstance {
        &self.instance
    }

    pub fn layout(&self) -> &InstanceLayout {
        &self.layout
    }

    pub fn data_dirs(&self) -> &DataDirs {
        &self.dirs
    }

    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    /// Plan with host paths (no virtual drive), e.g. for "Export launch command".
    pub fn preview_plan(&self) -> Result<BuiltPlan> {
        self.build_plan(&|p: &Path| p.to_path_buf())
    }

    /// Builds the `LaunchPlan`, mapping every path with `map` (identity or the
    /// virtual drive).
    pub fn build_plan(&self, map: &dyn Fn(&Path) -> PathBuf) -> Result<BuiltPlan> {
        let l = &self.layout;
        let m = |p: &Path| path_str(&map(p));
        let c = &self.credentials;
        let classpath: Vec<String> = self.classpath.iter().map(|p| m(p)).collect();
        let classpath = classpath.join(separator());

        let mut s = Substitutions::new();
        s.set("auth_player_name", c.name.clone())
            .set("auth_uuid", c.uuid_simple())
            .set_secret("auth_access_token", c.access_token.clone())
            .set("auth_xuid", c.xuid.clone().unwrap_or_default())
            .set("clientid", c.client_id.clone().unwrap_or_default())
            .set("user_type", c.user_type.as_str())
            .set("user_properties", "{}")
            .set("version_name", self.version_id.clone())
            .set("version_type", self.version_type.clone())
            .set("game_directory", m(&l.game_dir))
            .set("assets_root", m(&self.dirs.assets()))
            .set("assets_index_name", self.files.asset_index_id.clone())
            .set("game_assets", m(&self.files.game_assets))
            .set("natives_directory", m(&l.natives))
            .set("library_directory", m(&self.dirs.libraries()))
            // Launcher-written files read by the JVM (legacy agent textures).
            .set("hermes_launch_directory", m(&l.launch))
            .set("classpath", classpath.clone())
            .set("classpath_separator", separator())
            .set("launcher_name", LAUNCHER_NAME)
            .set("launcher_version", LAUNCHER_VERSION)
            .set("resolution_width", self.window.width.to_string())
            .set("resolution_height", self.window.height.to_string())
            .set("quickPlayPath", m(&l.game_dir.join("quickPlay").join("hermes.json")));
        if c.is_offline() {
            s.set("auth_session", "-");
        } else {
            s.set_secret(
                "auth_session",
                hermes_core::SecretString::new(format!("token:{}:{}", c.access_token.expose(), c.uuid_simple())),
            );
        }
        match &self.quick_play {
            Some(QuickPlay::Singleplayer(w)) => s.set("quickPlaySingleplayer", w.clone()),
            Some(QuickPlay::Multiplayer(a)) => s.set("quickPlayMultiplayer", a.clone()),
            Some(QuickPlay::Realms(r)) => s.set("quickPlayRealms", r.clone()),
            None => &mut s,
        };
        if let Some((_, file)) = &self.files.log_config {
            s.set("path", m(file));
        }

        let mut unknown = Vec::new();
        // ---- JVM
        let mut jvm: Vec<Arg> = self.base_jvm.iter().cloned().map(Arg::Plain).collect();
        jvm.push(Arg::Plain(format!("-Djava.io.tmpdir={}", m(&l.tmp))));
        jvm.push(Arg::Plain(format!("-Duser.home={}", m(&l.home))));
        if let Some(dir) = &self.lwjgl_library_path {
            // Load LWJGL natives straight from our folder: LWJGL's own extraction writes
            // Low-labelled DLLs that the sandbox mitigation refuses to load.
            jvm.push(Arg::Plain(format!("-Dorg.lwjgl.librarypath={}", m(dir))));
        }
        if !self.runtime_extract_properties.is_empty() {
            let dir = m(&l.natives.join(crate::prepare::RUNTIME_NATIVES_DIR));
            jvm.extend(self.runtime_extract_properties.iter().map(|p| Arg::Plain(format!("-D{p}={dir}"))));
        }
        if self.jna_boot_path {
            jvm.push(Arg::Plain(format!("-Djna.boot.library.path={}", m(&l.natives))));
        }
        if let Some((argument, _)) = &self.files.log_config {
            jvm.push(Arg::Plain("-Dlog4j2.formatMsgNoLookups=true".into()));
            jvm.push(s.apply(argument, &mut unknown));
        }

        let use_argfile = self.java.major >= 9;
        let mut raw_jvm = self.raw_jvm.clone();
        let mut argfile = None;
        let mut env_classpath = None;
        if let Some(i) = classpath_option_index(&raw_jvm)
            && raw_jvm[i + 1].contains("${classpath}")
        {
            if use_argfile {
                let host = l.launch.join("classpath.args");
                let value = s.apply(&raw_jvm[i + 1], &mut unknown);
                argfile = Some((host.clone(), classpath_argfile(value.expose())));
                raw_jvm.splice(i..i + 2, [format!("@{}", m(&host))]);
            } else {
                // Java 8: keep `-cp` unless the command line would be too long.
                let estimate = command_line_len(
                    &map(&self.java.path),
                    self.base_jvm
                        .iter()
                        .chain(&raw_jvm)
                        .chain(&self.raw_game)
                        .map(String::len)
                        .chain(std::iter::once(classpath.len() + 64 * 6)),
                );
                if estimate > COMMAND_LINE_BUDGET {
                    // `java` reads CLASSPATH when no -cp is given.
                    env_classpath = Some(classpath.clone());
                    raw_jvm.drain(i..i + 2);
                }
            }
        }
        jvm.extend(s.apply_all(&raw_jvm, &mut unknown));
        jvm.extend(self.extra_jvm.iter().cloned().map(Arg::Plain));

        // ---- game
        let mut game = s.apply_all(&self.raw_game, &mut unknown);
        if self.legacy_arguments {
            let has = |flag: &str| game.iter().any(|a| a.expose() == flag);
            if !has("--width") {
                game.extend([
                    Arg::plain("--width"),
                    Arg::Plain(self.window.width.to_string()),
                    Arg::plain("--height"),
                    Arg::Plain(self.window.height.to_string()),
                ]);
            }
        }
        if self.window.fullscreen && !game.iter().any(|a| a.expose() == "--fullscreen") {
            game.push(Arg::plain("--fullscreen"));
        }
        if let Some(QuickPlay::Multiplayer(addr)) = &self.quick_play
            && !self.quick_play_native
        {
            let (host, port) = split_server(addr);
            game.extend([
                Arg::plain("--server"),
                Arg::Plain(host),
                Arg::plain("--port"),
                Arg::Plain(port.unwrap_or(25565).to_string()),
            ]);
        }
        game.extend(self.extra_game.iter().cloned().map(Arg::Plain));
        let game = drop_empty_options(game);

        // ---- check the command line for Java 8
        let java = map(&self.java.path);
        let len =
            command_line_len(&java, jvm.iter().chain(&game).map(|a| a.expose().len()).chain([self.main_class.len()]));
        if len > COMMAND_LINE_BUDGET + 2_000 {
            return Err(LaunchError::CommandLineTooLong { len, major: self.java.major });
        }

        // ---- environment, grants
        let mut env = base_env(&m(&l.home), &m(&l.tmp));
        if let Some(dir) = &self.appdata_override {
            env.insert("APPDATA".into(), m(dir));
        }
        for (k, v) in &self.user_env {
            if !k.is_empty() && !k.contains(['=', '\0']) && !v.contains('\0') {
                env.retain(|e, _| !e.eq_ignore_ascii_case(k));
                env.insert(k.clone(), v.clone());
            }
        }
        if let Some(cp) = env_classpath {
            env.insert("CLASSPATH".into(), cp);
        }
        // `natives/` stays read-only: if the game could overwrite our (Medium-labelled) DLLs it
        // could bypass the IMAGE_LOAD_NO_LOW_LABEL mitigation. LWJGL is pointed at the
        // pre-extracted files with `org.lwjgl.librarypath` instead (see `prepare`).
        let mut read_only =
            vec![map(&self.dirs.libraries()), map(&self.dirs.assets()), map(&l.natives), map(&l.launch)];
        if let Some(parent) = self.files.client_jar.parent() {
            read_only.push(map(parent));
        }
        // `assets/skins` is the game's download cache for skins and capes: it drops a texture it
        // cannot save. The rest of `assets` stays read-only (docs/02 §2.1.5).
        let mut read_write = vec![map(&l.game_dir), map(&l.home), map(&l.tmp), map(&skins_cache_dir(&self.dirs))];
        read_write.extend(self.natives_writable.iter().map(|d| map(d)));

        for u in &unknown {
            tracing::warn!(placeholder = %u, "unknown placeholder kept literally");
        }
        Ok(BuiltPlan {
            plan: LaunchPlan {
                instance: self.instance.id.clone(),
                java,
                jvm_args: jvm,
                main_class: self.main_class.clone(),
                game_args: game,
                cwd: map(&l.game_dir),
                env,
                fs: FsGrants { read_only, read_write },
                network: NetworkIntent::default(),
                log_format: self.log_format,
            },
            argfile,
            unknown_placeholders: unknown,
        })
    }
}

/// Characters that may precede a path embedded in a free-form argument (`-Dx=C:\..`,
/// `-javaagent:C:\..`, `a;C:\..`, `@C:\..`, quotes).
fn embedded_path_starts_after(c: char) -> bool {
    matches!(c, '=' | ';' | ':' | '@' | '"' | '\'' | ',' | ' ' | '|')
}

/// Characters that may follow the folder of a mapping in an embedded path.
fn embedded_path_continues_with(c: char) -> bool {
    matches!(c, '\\' | '/' | ';' | '"' | '\'' | ',' | '|')
}

/// If `s[i..]` starts with `root` (case-insensitive, `\` and `/` equivalent), the byte length
/// of the match.
fn match_root_at(s: &str, i: usize, root: &str) -> Option<usize> {
    let mut chars = s[i..].char_indices();
    for rc in root.chars() {
        let (_, c) = chars.next()?;
        let same = if rc == '\\' || rc == '/' { c == '\\' || c == '/' } else { c.to_lowercase().eq(rc.to_lowercase()) };
        if !same {
            return None;
        }
    }
    Some(chars.next().map_or(s.len() - i, |(j, _)| j))
}

/// Rewrites host paths inside a virtual drive's folder that are embedded in a free-form string
/// (instance JVM arguments and environment typed by the user, or any argument the plan did not
/// map) to the drive. `None` when nothing changed.
///
/// With the sandbox, every path the game sees must be on the drive: `toRealPath()` on a host
/// path lists every ancestor (`C:\Users\<user>`), which the AppContainer may not do.
pub fn map_embedded_paths(s: &str, mappings: &[DriveMapping]) -> Option<String> {
    let mut roots: Vec<(&DriveMapping, String)> =
        mappings.iter().map(|m| (m, m.host_root.to_string_lossy().into_owned())).filter(|(_, r)| r.len() > 2).collect();
    // The most specific folder wins when folders are nested.
    roots.sort_by_key(|(_, r)| std::cmp::Reverse(r.len()));
    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    let mut i = 0;
    let mut prev: Option<char> = None;
    while i < s.len() {
        if prev.is_none_or(embedded_path_starts_after) {
            let hit = roots.iter().find_map(|(m, root)| {
                let len = match_root_at(s, i, root)?;
                let next = s[i + len..].chars().next();
                next.is_none_or(embedded_path_continues_with).then_some((m, len, next))
            });
            if let Some((m, len, next)) = hit {
                out.push(m.letter);
                out.push(':');
                if !matches!(next, Some('\\' | '/')) {
                    out.push('\\');
                }
                changed = true;
                i += len;
                prev = Some('\\');
                continue;
            }
        }
        let Some(c) = s[i..].chars().next() else { break };
        out.push(c);
        prev = Some(c);
        i += c.len_utf8();
    }
    changed.then_some(out)
}

impl BuiltPlan {
    /// Applies [`map_embedded_paths`] to every argument, environment value and the classpath
    /// `@argfile`. Returns how many strings were rewritten (a plan built through the drive
    /// mapping only needs it for user-provided values).
    pub fn map_embedded_paths(&mut self, mappings: &[DriveMapping]) -> usize {
        if mappings.is_empty() {
            return 0;
        }
        let mut n = 0;
        let mut fix = |s: &mut String, what: &str| {
            if let Some(mapped) = map_embedded_paths(s, mappings) {
                tracing::warn!(what, "host path rewritten to the virtual drive");
                *s = mapped;
                n += 1;
            }
        };
        for a in self.plan.jvm_args.iter_mut().chain(self.plan.game_args.iter_mut()) {
            if let Arg::Plain(s) = a {
                fix(s, "argument");
            }
        }
        for (k, v) in self.plan.env.iter_mut() {
            fix(v, k);
        }
        if let Some((_, contents)) = &mut self.argfile {
            fix(contents, "classpath argfile");
        }
        n
    }
}

/// Minimal environment: the game never inherits the launcher's environment.
/// `LOCALAPPDATA` is mandatory for AppContainer launches (see hermes-sandbox).
pub fn base_env(home: &str, tmp: &str) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        env.insert("SystemRoot".into(), root.clone());
        env.insert("windir".into(), root.clone());
        env.insert("SystemDrive".into(), root.get(..2).unwrap_or("C:").to_owned());
        env.insert("PATH".into(), format!(r"{root}\System32;{root};{root}\System32\Wbem"));
        env.insert("OS".into(), "Windows_NT".into());
        env.insert("USERPROFILE".into(), home.to_owned());
        env.insert("APPDATA".into(), format!(r"{home}\AppData\Roaming"));
        env.insert("LOCALAPPDATA".into(), format!(r"{home}\AppData\Local"));
        env.insert("TEMP".into(), tmp.to_owned());
        env.insert("TMP".into(), tmp.to_owned());
        for k in [
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
            "PROCESSOR_IDENTIFIER",
            "PROCESSOR_LEVEL",
            "PROCESSOR_REVISION",
        ] {
            if let Ok(v) = std::env::var(k) {
                env.insert(k.into(), v);
            }
        }
    } else {
        env.insert("HOME".into(), home.to_owned());
        env.insert("TMPDIR".into(), tmp.to_owned());
        env.insert("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into());
        for k in [
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
            "XDG_SESSION_TYPE",
            "LANG",
            "LC_ALL",
            "PULSE_SERVER",
            "__GL_THREADED_OPTIMIZATIONS",
        ] {
            if let Ok(v) = std::env::var(k) {
                env.insert(k.into(), v);
            }
        }
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_paths() {
        let l = InstanceLayout::new(Path::new("/data/instances/a-1"));
        assert!(l.game_dir.ends_with(".minecraft"));
        assert!(l.acl_ledger().starts_with(&l.hermes));
    }

    #[cfg(windows)]
    /// A Fabric-like prepared launch in the exe-dir layout (`<base>/data`, `config`, `cache`), with
    /// every kind of path the plan hands to the JVM, plus user values spelling host paths.
    fn fabric_like(base: &Path, major: u32) -> PreparedLaunch {
        let dirs = DataDirs { root: base.join("data"), config: base.join("config"), cache: base.join("cache") };
        dirs.ensure().unwrap();
        let repo = hermes_instance::InstanceRepo::new(dirs.clone());
        let instance = repo.create(hermes_instance::NewInstance::vanilla("mapping test", "1.21.1")).unwrap();
        let layout = InstanceLayout::new(&instance.dir);
        let lib = |rel: &str| dirs.libraries().join(rel);
        let classpath = vec![
            lib(r"net\fabricmc\fabric-loader\0.20.1\fabric-loader-0.20.1.jar"),
            lib(r"org\ow2\asm\asm\9.8\asm-9.8.jar"),
            dirs.versions().join("1.21.1").join("1.21.1.jar"),
        ];
        let java_home = dirs.java().join("mojang-21-windows-x64");
        let user_agent = layout.game_dir.join("agent.jar");
        let mut user_env = BTreeMap::new();
        user_env.insert("MY_MOD_DIR".to_owned(), layout.game_dir.join("mods").display().to_string());
        PreparedLaunch {
            lock: None,
            dirs: dirs.clone(),
            java: SelectedJava {
                path: java_home.join("bin").join("javaw.exe"),
                home: java_home,
                major,
                vm: hermes_java::VmKind::HotSpot,
                managed: true,
            },
            version_id: "fabric-loader-0.20.1-1.21.1".into(),
            game_version: "1.21.1".into(),
            version_type: "release".into(),
            main_class: "net.fabricmc.loader.impl.launch.knot.KnotClient".into(),
            raw_jvm: [
                "-Djava.library.path=${natives_directory}",
                "-DlibraryDirectory=${library_directory}",
                "-Dhermes.launch=${hermes_launch_directory}",
                "-p",
                "${library_directory}/a/a.jar${classpath_separator}${library_directory}/b/b.jar",
                "-cp",
                "${classpath}",
            ]
            .map(String::from)
            .to_vec(),
            raw_game: [
                "--gameDir",
                "${game_directory}",
                "--assetsDir",
                "${assets_root}",
                "--quickPlayPath",
                "${quickPlayPath}",
            ]
            .map(String::from)
            .to_vec(),
            base_jvm: vec!["-Xmx2G".into()],
            extra_jvm: vec![format!("-javaagent:{}=x", user_agent.display())],
            extra_game: vec![],
            classpath,
            files: GameFiles {
                client_jar: dirs.versions().join("1.21.1").join("1.21.1.jar"),
                log_config: Some((
                    "-Dlog4j.configurationFile=${path}".into(),
                    dirs.assets().join("log_configs").join("client-1.12.xml"),
                )),
                asset_index_id: "17".into(),
                asset_layout: hermes_meta::AssetLayout::Modern,
                game_assets: dirs.assets(),
            },
            credentials: Credentials::offline("Tester"),
            window: WindowSettings::default(),
            legacy_arguments: false,
            quick_play: None,
            quick_play_native: true,
            jna_boot_path: true,
            lwjgl_library_path: Some(layout.natives.clone()),
            natives_writable: vec![layout.natives.join("runtime")],
            runtime_extract_properties: vec!["jna.tmpdir", "io.netty.native.workdir"],
            user_env,
            appdata_override: None,
            policy: hermes_core::SandboxPolicy::for_profile(hermes_core::SandboxProfile::Balanced),
            log_format: LogFormat::Log4jXml,
            warnings: vec![],
            instance,
            layout,
        }
    }

    #[cfg(windows)]
    /// Every string of the plan that could carry a path.
    fn plan_strings(b: &BuiltPlan) -> Vec<String> {
        let p = &b.plan;
        let mut v: Vec<String> = p.jvm_args.iter().chain(&p.game_args).map(|a| a.expose().to_owned()).collect();
        v.extend(p.env.values().cloned());
        v.extend([p.java.display().to_string(), p.cwd.display().to_string()]);
        v.extend(p.fs.read_only.iter().chain(&p.fs.read_write).map(|d| d.display().to_string()));
        v.extend(b.argfile.iter().map(|(_, c)| c.clone()));
        v
    }

    #[test]
    #[cfg(windows)]
    fn sandboxed_plan_hands_the_jvm_no_host_path() {
        for major in [21, 8] {
            let tmp = tempfile::tempdir().unwrap();
            let base = tmp.path().join("Desktop").join("Hermes Test");
            let prepared = fabric_like(&base, major);
            let root = prepared.dirs.root.clone();
            let mappings = [DriveMapping::new('Z', &root)];
            let mut built = prepared.build_plan(&|p: &Path| hermes_sandbox::map_any(&mappings, p)).unwrap();
            // Only the user's values spell host paths; the plan maps everything else itself.
            assert_eq!(built.map_embedded_paths(&mappings), 2, "java {major}");
            let host = root.display().to_string().to_lowercase();
            let leaked: Vec<String> =
                plan_strings(&built).into_iter().filter(|s| s.to_lowercase().contains(&host)).collect();
            assert!(leaked.is_empty(), "java {major}: host paths handed to the JVM: {leaked:#?}");
            let jvm: Vec<&str> = built.plan.jvm_args.iter().map(|a| a.expose()).collect();
            assert!(jvm.iter().any(|a| a.starts_with(r"-DlibraryDirectory=Z:\libraries")), "{jvm:?}");
            assert!(
                jvm.contains(&r"-Djava.library.path=Z:\instances")
                    || jvm.iter().any(|a| a.starts_with(r"-Djava.library.path=Z:\instances\"))
            );
            assert!(
                jvm.iter()
                    .any(|a| a.starts_with(r"-javaagent:Z:\instances\") && a.ends_with(r"\.minecraft\agent.jar=x"))
            );
            let classpath = match &built.argfile {
                // The `@argfile` escapes backslashes.
                Some((_, contents)) => contents.replace(r"\\", r"\"),
                None => jvm[jvm.iter().position(|a| *a == "-cp").unwrap() + 1].to_owned(),
            };
            assert!(
                classpath.contains(r"Z:\libraries\net\fabricmc\fabric-loader\0.20.1\fabric-loader-0.20.1.jar"),
                "{classpath}"
            );
            assert!(built.plan.env["MY_MOD_DIR"].starts_with(r"Z:\instances\"));
            assert!(built.plan.java.starts_with(r"Z:\java\mojang-21-windows-x64"));
            // The config and cache folders (siblings of the data root) are never handed over.
            for other in [&prepared.dirs.config, &prepared.dirs.cache] {
                let o = other.display().to_string().to_lowercase();
                assert!(!plan_strings(&built).iter().any(|s| s.to_lowercase().contains(&o)));
            }
        }
    }

    #[test]
    fn embedded_host_paths_map_at_path_boundaries_only() {
        let m = [
            DriveMapping::new('Z', r"C:\Users\Me\Desktop\Hermes\data"),
            DriveMapping::new('Y', r"C:\Program Files\Java\jdk-25"),
        ];
        let map = |s: &str| map_embedded_paths(s, &m);
        assert_eq!(
            map(r"-javaagent:c:/users/me/desktop/hermes/data/instances/a/agent.jar=opt").as_deref(),
            Some(r"-javaagent:Z:/instances/a/agent.jar=opt")
        );
        assert_eq!(map(r"-Dx=C:\Users\Me\Desktop\Hermes\data").as_deref(), Some(r"-Dx=Z:\"));
        assert_eq!(
            map(r"C:\Users\Me\Desktop\Hermes\data\a.jar;C:\Program Files\Java\jdk-25\lib\x.jar;D:\other.jar")
                .as_deref(),
            Some(r"Z:\a.jar;Y:\lib\x.jar;D:\other.jar")
        );
        assert_eq!(map(r#""C:\Users\Me\Desktop\Hermes\data""#).as_deref(), Some(r#""Z:\""#));
        // Not the same folder, or not a path.
        assert_eq!(map(r"C:\Users\Me\Desktop\Hermes\data-old\a.jar"), None);
        assert_eq!(map(r"C:\Users\Me\Desktop\Hermes\data copy\a.jar"), None);
        assert_eq!(map(r"XC:\Users\Me\Desktop\Hermes\data\a.jar"), None);
        assert_eq!(map("-Xmx4G"), None);
        // Unicode user names.
        let u = [DriveMapping::new('Z', r"C:\Users\Jürgen\Hermes\data")];
        assert_eq!(map_embedded_paths(r"-Dp=C:\USERS\JÜRGEN\Hermes\data\x", &u).as_deref(), Some(r"-Dp=Z:\x"));
    }

    #[test]
    #[cfg(windows)]
    fn only_the_skin_cache_of_assets_is_writable() {
        let tmp = tempfile::tempdir().unwrap();
        let prepared = fabric_like(tmp.path(), 21);
        let mappings = [DriveMapping::new('Z', &prepared.dirs.root)];
        let fs = prepared.build_plan(&|p: &Path| hermes_sandbox::map_any(&mappings, p)).unwrap().plan.fs;
        assert!(fs.read_write.contains(&PathBuf::from(r"Z:\assets\skins")), "{:?}", fs.read_write);
        assert!(!fs.read_write.contains(&PathBuf::from(r"Z:\assets")));
        assert!(fs.read_only.contains(&PathBuf::from(r"Z:\assets")));
    }

    #[test]
    #[cfg(windows)]
    fn skin_cache_is_a_real_folder_even_if_a_link_took_its_place() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs =
            DataDirs { root: tmp.path().join("data"), config: tmp.path().join("c"), cache: tmp.path().join("k") };
        ensure_skins_cache(&dirs).unwrap();
        let skins = skins_cache_dir(&dirs);
        assert!(skins.is_dir());

        let target = tmp.path().join("elsewhere");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep.txt"), "x").unwrap();
        std::fs::remove_dir(&skins).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&skins)
            .arg(&target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(made.success(), "mklink /J failed");

        ensure_skins_cache(&dirs).unwrap();
        assert!(!std::fs::symlink_metadata(&skins).unwrap().file_type().is_symlink());
        assert!(skins.is_dir());
        assert!(target.join("keep.txt").is_file(), "the link's target is untouched");
    }

    #[test]
    fn env_is_minimal() {
        let env = base_env("H", "T");
        assert!(!env.contains_key("USERNAME"));
        assert!(!env.keys().any(|k| k.starts_with("CARGO")));
        if cfg!(windows) {
            assert_eq!(env["LOCALAPPDATA"], r"H\AppData\Local");
            assert_eq!(env["TEMP"], "T");
        }
    }
}
