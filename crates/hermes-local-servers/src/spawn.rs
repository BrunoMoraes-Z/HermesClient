//! Spawning server-side processes (the server JVM, Forge installers) through `hermes-sandbox`.
//!
//! - [`ServerIsolation::JobOnly`]: `SandboxProfile::Off` (Job Object: killed with Hermes, no
//!   child processes, optional memory limit, CPU/RAM accounting), real paths.
//! - [`ServerIsolation::AppContainer`]: `Balanced` AppContainer, network `AllowAll` (+ inbound
//!   capabilities for a listening server), filesystem limited to the server folder (RW) and
//!   the Java home (RO). The data root is exposed through the sandbox's virtual drive and every
//!   absolute path of the command line is translated, like `hermes-launch` does for the game
//!   (JDK `toRealPath()` needs list rights on every ancestor; see `hermes-sandbox/README.md`).
//!   A system JDK 24+ outside the data root gets its own drive.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, Permission, SandboxPolicy, SandboxProfile};
use hermes_sandbox::{DriveMapping, GameProcess, Sandbox, SpawnOptions, VirtualDrive, VirtualDriveGuard, map_any};

use crate::error::{Result, io_err};
use crate::server::{HERMES_DIR, ServerIsolation};

/// First JDK major that must run from a virtual drive when outside the data root.
const JAVA_HOME_DRIVE_MIN_MAJOR: u32 = 24;

/// A process to start.
#[derive(Debug, Clone)]
pub struct SpawnRequest {
    /// Sandbox identity (AppContainer profile `HermesClient.<id>`).
    pub identity: InstanceId,
    pub program: PathBuf,
    /// Arguments. Whole-argument absolute host paths, and `@<absolute path>` argument files,
    /// are translated to the virtual drive when isolated.
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub read_write: Vec<PathBuf>,
    pub read_only: Vec<PathBuf>,
    /// Extra environment (the process never inherits the launcher's).
    pub env: BTreeMap<String, String>,
    pub isolation: ServerIsolation,
    /// AppContainer: outbound network (`internetClient`).
    pub network: bool,
    /// AppContainer: accept inbound connections (a listening server).
    pub inbound: bool,
    pub stdin: bool,
    pub memory_limit_mb: Option<u64>,
    /// Hermes data root (virtual drive root when isolated).
    pub data_root: PathBuf,
    /// Java major of `program`, when it is a JVM (decides the JDK 24+ home drive).
    pub java_major: Option<u32>,
}

/// A running process plus the virtual drives it needs (dropped with it).
pub struct Spawned {
    pub process: GameProcess,
    _drives: Vec<VirtualDriveGuard>,
}

fn base_env(home: &str, tmp: &str) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        env.insert("SystemRoot".into(), root.clone());
        env.insert("windir".into(), root.clone());
        env.insert("PATH".into(), format!(r"{root}\System32"));
        // Required by CreateProcessW inside an AppContainer (see hermes-sandbox README).
        env.insert("LOCALAPPDATA".into(), home.to_owned());
        env.insert("APPDATA".into(), home.to_owned());
        env.insert("USERPROFILE".into(), home.to_owned());
    } else {
        env.insert("HOME".into(), home.to_owned());
        env.insert("PATH".into(), "/usr/bin:/bin".into());
    }
    env.insert("TEMP".into(), tmp.to_owned());
    env.insert("TMP".into(), tmp.to_owned());
    env
}

/// `<cwd>/.hermes/home` and `<cwd>/.hermes/tmp` (created).
pub(crate) fn scratch_dirs(cwd: &Path) -> Result<(PathBuf, PathBuf)> {
    let home = cwd.join(HERMES_DIR).join("home");
    let tmp = cwd.join(HERMES_DIR).join("tmp");
    for d in [&home, &tmp] {
        std::fs::create_dir_all(d).map_err(io_err(d))?;
    }
    Ok((home, tmp))
}

fn map_arg(drives: &[DriveMapping], a: &str) -> String {
    if drives.is_empty() {
        return a.to_owned();
    }
    if let Some(rest) = a.strip_prefix('@')
        && Path::new(rest).is_absolute()
    {
        return format!("@{}", map_any(drives, Path::new(rest)).display());
    }
    if Path::new(a).is_absolute() {
        return map_any(drives, Path::new(a)).display().to_string();
    }
    // `-Dkey=<absolute path>` (java.io.tmpdir, user.home).
    if let Some(prop) = a.strip_prefix("-D")
        && let Some((key, value)) = prop.split_once('=')
        && Path::new(value).is_absolute()
    {
        return format!("-D{key}={}", map_any(drives, Path::new(value)).display());
    }
    a.to_owned()
}

/// Spawns `req`. Must be called inside a tokio runtime.
pub fn spawn(req: &SpawnRequest) -> Result<Spawned> {
    let isolated = req.isolation == ServerIsolation::AppContainer;
    let mut guards = Vec::new();
    let mut drives: Vec<DriveMapping> = Vec::new();
    let mut options = SpawnOptions { stdin_pipe: req.stdin, ..SpawnOptions::default() };
    if isolated {
        let g = VirtualDrive::acquire(&req.data_root)?;
        options.virtual_drive = g.mapping().cloned();
        drives.extend(g.mapping().cloned());
        guards.push(g);
        let home = req.program.parent().and_then(Path::parent).map(Path::to_path_buf);
        if cfg!(windows)
            && req.java_major.is_some_and(|m| m >= JAVA_HOME_DRIVE_MIN_MAJOR)
            && let Some(home) = home.filter(|h| !h.starts_with(&req.data_root))
        {
            let g = VirtualDrive::acquire(&home)?;
            if let Some(l) = g.letter() {
                let m = DriveMapping::new(l, home.clone());
                options.extra_drives.push(m.clone());
                drives.push(m);
            }
            guards.push(g);
        }
        options.allow_inbound = req.inbound;
    }
    let map = |p: &Path| if drives.is_empty() { p.to_path_buf() } else { map_any(&drives, p) };
    let (home, tmp) = scratch_dirs(&req.cwd)?;
    let mut env = base_env(&map(&home).display().to_string(), &map(&tmp).display().to_string());
    env.extend(req.env.clone());
    let mut args = req.args.iter().map(|a| map_arg(&drives, a));
    let main = args.next().unwrap_or_default();
    let plan = LaunchPlan {
        instance: req.identity.clone(),
        java: map(&req.program),
        jvm_args: Vec::new(),
        main_class: main,
        game_args: args.map(Arg::Plain).collect(),
        cwd: map(&req.cwd),
        env,
        fs: FsGrants {
            read_only: req.read_only.iter().map(|p| map(p)).collect(),
            read_write: req.read_write.iter().map(|p| map(p)).collect(),
        },
        network: NetworkIntent::default(),
        log_format: LogFormat::PlainText,
    };
    let mut policy = SandboxPolicy::for_profile(if isolated { SandboxProfile::Balanced } else { SandboxProfile::Off });
    policy.network = if !isolated || req.network { NetworkPolicy::AllowAll } else { NetworkPolicy::Blocked };
    policy.allow_child_processes = false;
    policy.extra_mounts.clear();
    policy.memory_limit_mb = req.memory_limit_mb;
    // No loopback exemption for an isolated server: it would not let clients on this PC in
    // (inbound loopback into an AppContainer stays blocked, measured), only let the server reach
    // services on this PC.
    policy.loopback = Permission::Deny;
    let process = Sandbox::spawn(&plan, &policy, &options)?;
    tracing::info!(
        identity = %req.identity,
        isolation = ?process.report().isolation,
        capabilities = ?process.report().capabilities,
        "local server process started"
    );
    Ok(Spawned { process, _drives: guards })
}

/// Sandbox identity of a server (`srv-<id>`, truncated to the id limit).
pub fn server_identity(id: &InstanceId) -> InstanceId {
    let raw: String = format!("srv-{id}").chars().take(64).collect();
    InstanceId::parse(raw.trim_end_matches('-')).unwrap_or_else(|| id.clone())
}

/// Sandbox identity used for server installers.
pub fn installer_identity() -> InstanceId {
    InstanceId::parse("server-installer").unwrap_or_else(|| InstanceId::from_name("server-installer", "0000"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn args_are_mapped_to_the_drive() {
        let root = if cfg!(windows) { PathBuf::from(r"C:\data") } else { PathBuf::from("/data") };
        let d = vec![DriveMapping::new('X', root.clone())];
        let inside = root.join("servers").join("s").join("args.txt");
        let mapped = map_arg(&d, &format!("@{}", inside.display()));
        assert!(mapped.starts_with('@') && !mapped.contains("data"), "{mapped}");
        assert_eq!(map_arg(&d, "nogui"), "nogui");
        let prop = map_arg(&d, &format!("-Djava.io.tmpdir={}", root.join("tmp").display()));
        assert!(prop.starts_with("-Djava.io.tmpdir=") && !prop.contains("data"), "{prop}");
        assert_eq!(map_arg(&[], &inside.display().to_string()), inside.display().to_string());
    }

    #[test]
    fn identity_is_valid() {
        let id = InstanceId::parse("my-server-ab12").unwrap();
        assert_eq!(server_identity(&id).as_str(), "srv-my-server-ab12");
        let long = InstanceId::parse(&"a".repeat(64)).unwrap();
        assert!(server_identity(&long).as_str().len() <= 64);
    }
}
