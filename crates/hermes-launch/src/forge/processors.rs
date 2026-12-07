//! Install-time *processors* (third-party Java tools declared by the installer).
//!
//! The installer pipeline builds a [`ProcessorInvocation`] per client-side processor (classpath,
//! `Main-Class`, substituted arguments, filesystem grants) and hands it to a
//! [`ProcessorRunner`]. Production uses [`SandboxedProcessorRunner`], which runs the JVM through
//! `hermes-sandbox` with networking **blocked**, read-only access to the libraries/installer and
//! read-write access only to the work directory and the output folders.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use hermes_meta::MavenCoord;
use hermes_sandbox::{DriveMapping, Sandbox, SpawnOptions, VirtualDrive, map_any};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use super::archive::join_relative;
use super::error::{ForgeError, Result};

/// One processor execution, fully resolved (no placeholders left).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessorInvocation {
    /// Position in `install_profile.json` `processors` (for diagnostics).
    pub index: usize,
    /// Maven coordinate of the processor jar.
    pub jar: String,
    /// Java executable (the runtime selected for the game version).
    pub java: PathBuf,
    /// `Main-Class` read from the processor jar manifest.
    pub main_class: String,
    /// Processor jar followed by its declared classpath.
    pub classpath: Vec<PathBuf>,
    /// Substituted arguments.
    pub args: Vec<String>,
    /// Scratch directory (working directory, temp dir, extracted installer data).
    pub work_dir: PathBuf,
    /// Paths the processor may read (libraries, installer, Minecraft jar).
    pub read_only: Vec<PathBuf>,
    /// Paths the processor may write (work dir and the folders of its outputs).
    pub read_write: Vec<PathBuf>,
}

/// Result of a processor run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessorOutput {
    pub exit_code: i64,
    /// Last few KiB of stdout+stderr (diagnostics).
    pub log_tail: String,
}

/// Executes processors. [`SandboxedProcessorRunner`] in production; tests use a fake.
#[async_trait]
pub trait ProcessorRunner: Send + Sync {
    async fn run(
        &self,
        invocation: &ProcessorInvocation,
        cancel: &CancellationToken,
    ) -> Result<ProcessorOutput>;
}

/// Runs processors inside `hermes-sandbox`: AppContainer + Job Object on Windows, network
/// [`NetworkPolicy::Blocked`], no child processes, environment built from scratch.
///
/// With [`SandboxedProcessorRunner::virtual_drive_root`] set (recommended: the data root), the
/// root is exposed through the sandbox's virtual drive ([`VirtualDrive`]) and every path of the
/// plan inside it is translated, so the JDK's `toRealPath` (which needs list rights on every
/// ancestor folder, see `crates/hermes-sandbox/README.md`) works for libraries, the work dir
/// and Hermes-managed runtimes. A system JDK 24+ outside the root (which cannot load
/// `java.security` through real paths in the AppContainer) gets its own extra drive, like the
/// game (`SelectedJava::needs_home_drive`); other paths outside the root are kept as is.
#[derive(Debug, Clone)]
pub struct SandboxedProcessorRunner {
    /// Identity of the sandbox (AppContainer `HermesClient.<id>`). All installs share one.
    pub instance: InstanceId,
    /// `Balanced` by default (AppContainer). `Off` only runs a Job Object (Linux/macOS today).
    pub profile: SandboxProfile,
    pub options: SpawnOptions,
    /// Per-processor time limit.
    pub timeout: Duration,
    /// Job memory limit (MiB) for the processor JVM.
    pub memory_limit_mb: Option<u64>,
    /// Host folder exposed through the virtual drive while a processor runs (`None`: real paths).
    pub virtual_drive_root: Option<PathBuf>,
}

impl Default for SandboxedProcessorRunner {
    fn default() -> Self {
        Self {
            instance: installer_sandbox_id(),
            profile: SandboxProfile::Balanced,
            options: SpawnOptions::default(),
            timeout: Duration::from_secs(20 * 60),
            memory_limit_mb: Some(4096),
            virtual_drive_root: None,
        }
    }
}

/// Home of `java` (`<home>/bin/java[.exe]`) when it must be exposed through its own virtual
/// drive: outside `root` and major ≥ [`crate::JAVA_HOME_DRIVE_MIN_MAJOR`] (read from the
/// home's `release` file; unknown versions are left alone).
pub fn java_home_needing_drive(java: &Path, root: &Path) -> Option<PathBuf> {
    let home = java.parent()?.parent()?;
    if home.starts_with(root) {
        return None;
    }
    let major = hermes_java::read_release(home)?.major()?;
    (major >= crate::JAVA_HOME_DRIVE_MIN_MAJOR).then(|| home.to_path_buf())
}

/// Sandbox identity used for installer processors (`HermesClient.forge-installer`).
pub fn installer_sandbox_id() -> InstanceId {
    // Invariant: a constant lowercase id accepted by `InstanceId::parse`.
    InstanceId::parse("forge-installer").unwrap_or_else(|| InstanceId::from_name("forge", "inst"))
}

const LOG_TAIL_BYTES: usize = 16 * 1024;

impl SandboxedProcessorRunner {
    /// Default runner exposing `data_root` through the virtual drive.
    pub fn for_data_root(data_root: impl Into<PathBuf>) -> Self {
        Self {
            virtual_drive_root: Some(data_root.into()),
            ..Self::default()
        }
    }

    /// Builds the [`LaunchPlan`] for an invocation (exposed for diagnostics and tests).
    /// Every path inside one of `drives` (data root, Java home) is translated to its drive.
    pub fn plan(&self, inv: &ProcessorInvocation, drives: &[DriveMapping]) -> Result<LaunchPlan> {
        let host_tmp = inv.work_dir.join("tmp");
        let host_home = inv.work_dir.join("home");
        for d in [&host_tmp, &host_home] {
            std::fs::create_dir_all(d).map_err(|e| ForgeError::io(d, e))?;
        }
        let map = |p: &Path| map_any(drives, p);
        let (tmp, home) = (map(&host_tmp), map(&host_home));
        let sep = if cfg!(windows) { ';' } else { ':' };
        let mut cp = String::new();
        for (i, p) in inv.classpath.iter().enumerate() {
            let p = map(p);
            let s = p.to_string_lossy();
            if s.contains(sep) {
                return Err(ForgeError::UnsafePath(s.into_owned()));
            }
            if i > 0 {
                cp.push(sep);
            }
            cp.push_str(&s);
        }
        let jvm_args = vec![
            Arg::plain("-XX:-UsePerfData"),
            Arg::plain(format!("-Djava.io.tmpdir={}", tmp.display())),
            Arg::plain(format!("-Duser.home={}", home.display())),
            Arg::plain("-cp"),
            Arg::plain(cp),
        ];
        let mut env = BTreeMap::new();
        if cfg!(windows) {
            let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
            env.insert("SystemRoot".into(), root.clone());
            env.insert("windir".into(), root.clone());
            env.insert("PATH".into(), format!(r"{root}\System32"));
            // Required by CreateProcessW inside an AppContainer (see hermes-sandbox README).
            env.insert("LOCALAPPDATA".into(), home.display().to_string());
            env.insert("APPDATA".into(), home.display().to_string());
            env.insert("USERPROFILE".into(), home.display().to_string());
        } else {
            env.insert("HOME".into(), home.display().to_string());
            env.insert("PATH".into(), "/usr/bin:/bin".into());
        }
        env.insert("TEMP".into(), tmp.display().to_string());
        env.insert("TMP".into(), tmp.display().to_string());
        let mut read_write = inv.read_write.clone();
        if !read_write.contains(&inv.work_dir) {
            read_write.push(inv.work_dir.clone());
        }
        // Whole-argument absolute paths are translated; other arguments are kept verbatim.
        let game_args = inv
            .args
            .iter()
            .map(|a| {
                let p = Path::new(a);
                if !drives.is_empty() && p.is_absolute() {
                    Arg::plain(path_string(&map(p)))
                } else {
                    Arg::plain(a)
                }
            })
            .collect();
        Ok(LaunchPlan {
            instance: self.instance.clone(),
            java: map(&inv.java),
            jvm_args,
            main_class: inv.main_class.clone(),
            game_args,
            cwd: map(&inv.work_dir),
            env,
            fs: FsGrants {
                read_only: inv.read_only.iter().map(|p| map(p)).collect(),
                read_write: read_write.iter().map(|p| map(p)).collect(),
            },
            network: NetworkIntent::default(),
            log_format: LogFormat::PlainText,
        })
    }

    fn policy(&self) -> SandboxPolicy {
        let mut policy = SandboxPolicy::for_profile(self.profile);
        policy.network = NetworkPolicy::Blocked;
        policy.allow_child_processes = false;
        policy.extra_mounts.clear();
        policy.memory_limit_mb = self.memory_limit_mb;
        policy
    }
}

#[async_trait]
impl ProcessorRunner for SandboxedProcessorRunner {
    async fn run(
        &self,
        inv: &ProcessorInvocation,
        cancel: &CancellationToken,
    ) -> Result<ProcessorOutput> {
        // Held until the processor exits: dropping the last guard removes the drive.
        let guard = match &self.virtual_drive_root {
            Some(root) => Some(VirtualDrive::acquire(root)?),
            None => None,
        };
        let mapping = guard.as_ref().and_then(|g| g.mapping()).cloned();
        // System JDK 24+ outside the data root: its home on its own drive (held like `guard`).
        let java_guard = match (&self.virtual_drive_root, cfg!(windows) && self.profile != SandboxProfile::Off) {
            (Some(root), true) => match java_home_needing_drive(&inv.java, root) {
                Some(home) => Some((VirtualDrive::acquire(&home)?, home)),
                None => None,
            },
            _ => None,
        };
        let java_mapping: Option<DriveMapping> = java_guard
            .as_ref()
            .and_then(|(g, home)| g.letter().map(|l| DriveMapping::new(l, home.clone())));
        let drives: Vec<DriveMapping> = mapping.iter().chain(&java_mapping).cloned().collect();
        let plan = self.plan(inv, &drives)?;
        let mut options = self.options.clone();
        options.virtual_drive = mapping;
        options.extra_drives.extend(java_mapping);
        let mut process = Sandbox::spawn(&plan, &self.policy(), &options)?;
        tracing::info!(
            processor = %inv.jar,
            isolation = ?process.report().isolation,
            drive = ?guard.as_ref().and_then(|g| g.letter()),
            grants = process.report().acl_grants.len(),
            "running installer processor in the sandbox"
        );
        let stdout = process.take_stdout();
        let stderr = process.take_stderr();
        let read_all = |out: Option<hermes_sandbox::ProcessOutput>| async move {
            let mut buf = Vec::new();
            if let Some(mut o) = out {
                let mut chunk = vec![0u8; 16 * 1024];
                loop {
                    match o.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if buf.len() > 4 * LOG_TAIL_BYTES {
                                buf.drain(..buf.len() - LOG_TAIL_BYTES);
                            }
                        }
                    }
                }
            }
            buf
        };
        let readers = async { tokio::join!(read_all(stdout), read_all(stderr)) };
        let waited = async {
            let (out, err) = readers.await;
            let status = process.wait().await;
            (status, out, err)
        };
        let result = tokio::select! {
            r = tokio::time::timeout(self.timeout, waited) => r,
            _ = cancel.cancelled() => {
                let _ = process.kill();
                return Err(ForgeError::Cancelled);
            }
        };
        let Ok((status, out, err)) = result else {
            let _ = process.kill();
            return Err(ForgeError::ProcessorTimeout {
                index: inv.index,
                jar: inv.jar.clone(),
            });
        };
        let status = status?;
        let mut log = String::from_utf8_lossy(&out).into_owned();
        log.push_str(&String::from_utf8_lossy(&err));
        Ok(ProcessorOutput {
            exit_code: status.code,
            log_tail: tail(&log, LOG_TAIL_BYTES),
        })
    }
}

pub(crate) fn tail(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut start = s.len() - max;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_owned()
}

/// Absolute path of a Maven artifact under `libraries`.
pub(crate) fn maven_file(libraries: &Path, coord: &str) -> Result<PathBuf> {
    let c = MavenCoord::parse(coord)?;
    join_relative(libraries, &c.path())
}

/// Resolves a `data` value for the client side:
/// `[coord]` → library path; `'literal'` → literal; `/path` → file extracted from the installer
/// into `extracted_root`; anything else → literal.
pub(crate) fn resolve_data_value(
    value: &str,
    libraries: &Path,
    extracted_root: &Path,
) -> Result<String> {
    if let Some(coord) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        return Ok(path_string(&maven_file(libraries, coord)?));
    }
    if let Some(lit) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        return Ok(lit.to_owned());
    }
    if let Some(rel) = value.strip_prefix('/') {
        return Ok(path_string(&join_relative(extracted_root, rel)?));
    }
    Ok(value.to_owned())
}

/// Substitutes a processor argument (or output key/value):
/// a whole `[coord]` → library path; `{KEY}` anywhere → `data[KEY]` (unknown key = error);
/// `\x` → literal `x`.
pub(crate) fn substitute(
    arg: &str,
    data: &BTreeMap<String, String>,
    libraries: &Path,
) -> Result<String> {
    if let Some(coord) = arg.strip_prefix('[').and_then(|a| a.strip_suffix(']')) {
        return Ok(path_string(&maven_file(libraries, coord)?));
    }
    let mut out = String::with_capacity(arg.len());
    let mut chars = arg.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            '{' => {
                let rest = chars.as_str();
                match rest.find('}') {
                    Some(end) => {
                        let key = &rest[..end];
                        let value = data
                            .get(key)
                            .ok_or_else(|| ForgeError::MissingData(key.to_owned()))?;
                        out.push_str(value);
                        chars = rest[end + 1..].chars();
                    }
                    None => out.push('{'),
                }
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}

pub(crate) fn path_string(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitution() {
        let libs = Path::new("L");
        let mut data = BTreeMap::new();
        data.insert("SIDE".to_owned(), "client".to_owned());
        data.insert("MC".to_owned(), "x.jar".to_owned());
        assert_eq!(substitute("{SIDE}", &data, libs).unwrap(), "client");
        assert_eq!(
            substitute("--in={MC}!", &data, libs).unwrap(),
            "--in=x.jar!"
        );
        assert_eq!(substitute(r"\{SIDE}", &data, libs).unwrap(), "{SIDE}");
        assert_eq!(substitute("{open", &data, libs).unwrap(), "{open");
        assert!(matches!(
            substitute("{NOPE}", &data, libs),
            Err(ForgeError::MissingData(k)) if k == "NOPE"
        ));
        let p = substitute("[a.b:c:1:x@txt]", &data, libs).unwrap();
        assert_eq!(PathBuf::from(p), Path::new("L/a/b/c/1/c-1-x.txt"));
        assert!(substitute("[a:../b:1]", &data, libs).is_err());
    }

    #[test]
    fn data_values() {
        let (l, x) = (Path::new("L"), Path::new("X"));
        assert_eq!(resolve_data_value("'abc'", l, x).unwrap(), "abc");
        assert_eq!(
            PathBuf::from(resolve_data_value("/data/client.lzma", l, x).unwrap()),
            Path::new("X/data/client.lzma")
        );
        assert!(resolve_data_value("/../evil", l, x).is_err());
        assert_eq!(resolve_data_value("plain", l, x).unwrap(), "plain");
    }

    #[test]
    fn plan_has_blocked_network_and_grants() {
        let dir = tempfile::tempdir().unwrap();
        let runner = SandboxedProcessorRunner::default();
        let inv = ProcessorInvocation {
            index: 0,
            jar: "a:b:1".into(),
            java: dir.path().join("java"),
            main_class: "Main".into(),
            classpath: vec![dir.path().join("a.jar"), dir.path().join("b.jar")],
            args: vec!["--x".into()],
            work_dir: dir.path().join("work"),
            read_only: vec![dir.path().join("libs")],
            read_write: vec![dir.path().join("out")],
        };
        let plan = runner.plan(&inv, &[]).unwrap();
        assert_eq!(runner.policy().network, NetworkPolicy::Blocked);
        assert!(!runner.policy().allow_child_processes);
        assert!(plan.fs.read_write.contains(&inv.work_dir));
        assert_eq!(plan.fs.read_only, inv.read_only);
        assert!(plan.jvm_args.iter().any(|a| a.expose() == "-cp"));
        assert_eq!(plan.main_class, "Main");

        // With a virtual drive, paths inside the root are translated; others are kept.
        let drive = DriveMapping::new('Y', dir.path());
        let mut inv = inv;
        inv.args
            .push(path_string(&dir.path().join("libs").join("x.jar")));
        inv.java = PathBuf::from(if cfg!(windows) {
            r"C:\Program Files\Java\bin\java.exe"
        } else {
            "/usr/bin/java"
        });
        let plan = runner.plan(&inv, std::slice::from_ref(&drive)).unwrap();
        if cfg!(windows) {
            assert_eq!(plan.cwd, Path::new(r"Y:\work"));
            assert_eq!(plan.fs.read_only, vec![PathBuf::from(r"Y:\libs")]);
            assert_eq!(plan.game_args[1].expose(), r"Y:\libs\x.jar");
            assert_eq!(plan.java, inv.java);
            assert!(
                plan.jvm_args
                    .iter()
                    .any(|a| a.expose() == r"-Djava.io.tmpdir=Y:\work\tmp")
            );
        }
    }

    #[test]
    fn system_jdk_24_home_gets_its_own_drive() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let jdk = |name: &str, version: &str| {
            let home = dir.path().join(name);
            std::fs::create_dir_all(home.join("bin")).unwrap();
            std::fs::write(home.join("release"), format!("JAVA_VERSION=\"{version}\"\n")).unwrap();
            home
        };
        let j25 = jdk("jdk-25", "25.0.1");
        let j21 = jdk("jdk-21", "21.0.5");
        let java = |home: &Path| home.join("bin").join("java.exe");
        assert_eq!(java_home_needing_drive(&java(&j25), &root), Some(j25.clone()));
        assert_eq!(java_home_needing_drive(&java(&j21), &root), None);
        assert_eq!(java_home_needing_drive(&java(&dir.path().join("nojdk")), &root), None);
        // Inside the data root: reached through the data drive instead.
        let managed = root.join("java").join("jdk-25");
        std::fs::create_dir_all(managed.join("bin")).unwrap();
        std::fs::write(managed.join("release"), "JAVA_VERSION=\"25\"\n").unwrap();
        assert_eq!(java_home_needing_drive(&java(&managed), &root), None);

        // Both drives translate their paths in the plan.
        let runner = SandboxedProcessorRunner::default();
        let inv = ProcessorInvocation {
            index: 0,
            jar: "a:b:1".into(),
            java: java(&j25),
            main_class: "Main".into(),
            classpath: vec![root.join("libraries").join("a.jar")],
            args: vec![],
            work_dir: root.join("work"),
            read_only: vec![root.join("libraries")],
            read_write: vec![],
        };
        let drives = [DriveMapping::new('Z', &root), DriveMapping::new('Y', &j25)];
        let plan = runner.plan(&inv, &drives).unwrap();
        if cfg!(windows) {
            assert_eq!(plan.java, Path::new(r"Y:\bin\java.exe"));
            assert_eq!(plan.cwd, Path::new(r"Z:\work"));
        }
    }
}
