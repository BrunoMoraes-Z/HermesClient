//! Authoritative validation: runs `java -XshowSettings:properties -version` and parses the output.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::model::{Arch, JavaInstall, JavaSource, VmKind, launch_binary_for, parse_major};
use crate::{JavaError, Result};

/// Default validation timeout.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Captured output limit per stream (guards against binaries that flood output).
const OUTPUT_LIMIT: u64 = 1024 * 1024;

/// Environment variables that inject hidden JVM flags (removed when running).
pub(crate) const INJECTING_ENV: [&str; 3] = ["JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS"];

/// Data extracted from the JVM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeResult {
    pub version: String,
    pub major: u32,
    pub vendor: String,
    /// Raw `os.arch`.
    pub os_arch: String,
    pub home: PathBuf,
    #[serde(default)]
    pub vm_name: String,
    /// `sun.arch.data.model` (32/64), when present.
    #[serde(default)]
    pub bits: Option<u8>,
}

impl ProbeResult {
    pub fn arch(&self) -> Arch {
        let arch = Arch::from_os_arch(&self.os_arch);
        match (arch, self.bits) {
            (Arch::Other, Some(32)) => Arch::X86,
            _ => arch,
        }
    }

    /// Converts into a [`JavaInstall`], using `probe_bin` (java/java.exe) to pick the launch binary.
    pub fn into_install(self, probe_bin: &Path, source: JavaSource) -> JavaInstall {
        JavaInstall {
            path: launch_binary_for(probe_bin),
            arch: self.arch(),
            vm: VmKind::from_vm_name(&self.vm_name),
            home: self.home,
            major: self.major,
            version: self.version,
            vendor: self.vendor,
            source,
            other_sources: Vec::new(),
        }
    }
}

/// Parses `-XshowSettings:properties` output (`    key = value` lines; multi-line values continue
/// with deeper indentation). Returns every property found.
pub fn parse_properties(output: &str) -> BTreeMap<String, String> {
    let mut props = BTreeMap::new();
    for line in output.lines() {
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        // Properties are indented by 4 spaces; continuation lines (multi-line values) by 8.
        if indent == 0 || indent > 6 {
            continue;
        }
        let Some((k, v)) = line.trim().split_once(" = ").or_else(|| line.trim().strip_suffix(" =").map(|k| (k, ""))) else {
            continue;
        };
        let k = k.trim();
        if k.is_empty() || k.contains(' ') {
            continue;
        }
        props.insert(k.to_owned(), v.trim().to_owned());
    }
    props
}

/// Parses the full output (stderr + stdout) of `java -XshowSettings:properties -version`.
pub fn parse_show_settings(output: &str) -> Option<ProbeResult> {
    let props = parse_properties(output);
    let version = props.get("java.version")?.clone();
    let major = parse_major(&version)?;
    let os_arch = props.get("os.arch")?.clone();
    let home = props.get("java.home")?;
    if home.is_empty() {
        return None;
    }
    let vendor = props
        .get("java.vendor")
        .filter(|v| !v.is_empty())
        .or_else(|| props.get("java.vm.vendor"))
        .cloned()
        .unwrap_or_default();
    Some(ProbeResult {
        version,
        major,
        vendor,
        os_arch,
        home: PathBuf::from(home),
        vm_name: props.get("java.vm.name").cloned().unwrap_or_default(),
        bits: props.get("sun.arch.data.model").and_then(|b| b.parse().ok()),
    })
}

/// Captured output of a process.
pub(crate) struct Captured {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `program args...` without a console window, without flag-injecting variables, with a timeout and output limit.
pub(crate) async fn run_capture(program: &Path, args: &[String], timeout: Duration) -> Result<Captured> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for var in INJECTING_ENV {
        cmd.env_remove(var);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|source| JavaError::Spawn { path: program.to_owned(), source })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let work = async {
        let (out, err) = tokio::join!(read_limited(stdout), read_limited(stderr));
        let status = child.wait().await;
        (out, err, status)
    };
    match tokio::time::timeout(timeout, work).await {
        Ok((stdout, stderr, status)) => {
            let status = status.map_err(|source| JavaError::Spawn { path: program.to_owned(), source })?;
            Ok(Captured { success: status.success(), stdout, stderr })
        }
        Err(_) => Err(JavaError::Timeout { path: program.to_owned(), secs: timeout.as_secs() }),
    }
}

async fn read_limited<R: AsyncRead + Unpin>(stream: Option<R>) -> String {
    let Some(stream) = stream else { return String::new() };
    let mut buf = Vec::new();
    let _ = stream.take(OUTPUT_LIMIT).read_to_end(&mut buf).await;
    String::from_utf8_lossy(&buf).into_owned()
}

/// Runs the Java at `java_bin` (use `java.exe`, not `javaw.exe`) and extracts version, vendor, arch and home.
pub async fn probe_java(java_bin: &Path, timeout: Duration) -> Result<ProbeResult> {
    let args = ["-XshowSettings:properties".to_owned(), "-version".to_owned()];
    let out = run_capture(java_bin, &args, timeout).await?;
    let text = format!("{}\n{}", out.stderr, out.stdout);
    parse_show_settings(&text).ok_or_else(|| JavaError::BadOutput {
        path: java_bin.to_owned(),
        reason: if out.success {
            "missing java.version/os.arch/java.home properties".into()
        } else {
            first_line(&out.stderr)
        },
    })
}

fn first_line(s: &str) -> String {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("no output").chars().take(300).collect()
}
