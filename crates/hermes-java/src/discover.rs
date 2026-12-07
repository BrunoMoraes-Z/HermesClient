//! Candidate discovery (cheap scan) and detection (cached validation).

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use futures::StreamExt;

use crate::cache::{DetectCache, Fingerprint};
use crate::model::{JavaInstall, JavaSource, java_in_bin};
use crate::probe::{PROBE_TIMEOUT, probe_java};

/// Limits of the recursive scan of the official launcher `runtime/` folders.
const RUNTIME_SCAN_DEPTH: usize = 6;
const RUNTIME_SCAN_MAX_DIRS: usize = 4000;
/// Concurrent validations.
const PROBE_PARALLEL: usize = 4;

/// A candidate Java binary (not validated yet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Validation binary (`java`/`java.exe`), canonical path.
    pub probe_bin: PathBuf,
    pub source: JavaSource,
}

/// What to scan. Use [`DiscoverOptions::from_env`] in production; tests build the struct by hand.
#[derive(Debug, Clone, Default)]
pub struct DiscoverOptions {
    /// `<data>/java` (managed runtimes: each subfolder is a `JAVA_HOME`).
    pub managed_dir: Option<PathBuf>,
    /// Value of `JAVA_HOME`.
    pub java_home: Option<PathBuf>,
    /// Value of `PATH`.
    pub path_var: Option<OsString>,
    /// Explicit paths (homes or binaries): `HERMES_JAVA_PATHS` and manual entries.
    pub explicit: Vec<PathBuf>,
    /// Folders whose subfolders are user `JAVA_HOME`s (`~/.jdks`, SDKMAN, asdf...).
    pub user_parent_dirs: Vec<PathBuf>,
    /// Common OS folders whose subfolders are `JAVA_HOME`s.
    pub common_parent_dirs: Vec<PathBuf>,
    /// Official launcher `runtime/` folders (recursive search for `bin/java`).
    pub minecraft_runtime_dirs: Vec<PathBuf>,
    /// Query the registry (Windows) and `java_home -V` (macOS).
    pub query_system: bool,
}

impl DiscoverOptions {
    /// Builds the sources from the process environment and the current OS.
    pub fn from_env(managed_dir: impl Into<PathBuf>) -> Self {
        let env_path = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = if cfg!(windows) { env_path("USERPROFILE") } else { env_path("HOME") };
        let explicit = std::env::var_os("HERMES_JAVA_PATHS")
            .map(|v| std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()).collect())
            .unwrap_or_default();
        let mut user = Vec::new();
        let mut common = Vec::new();
        let mut runtimes = Vec::new();
        if let Some(h) = &home {
            user.push(h.join(".jdks"));
        }
        if cfg!(windows) {
            let mut pf: Vec<PathBuf> =
                ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"].iter().filter_map(|k| env_path(k)).collect();
            pf.dedup();
            for base in pf {
                for vendor in [
                    "Java",
                    "Eclipse Adoptium",
                    "Eclipse Foundation",
                    "AdoptOpenJDK",
                    "Zulu",
                    "Microsoft",
                    "BellSoft",
                    "Amazon Corretto",
                    "Semeru",
                    "OpenJDK",
                ] {
                    common.push(base.join(vendor));
                }
            }
            if let Some(h) = &home {
                user.push(h.join("scoop").join("apps"));
            }
            if let Some(appdata) = env_path("APPDATA") {
                runtimes.push(appdata.join(".minecraft").join("runtime"));
            }
            if let Some(local) = env_path("LOCALAPPDATA") {
                runtimes.push(
                    local.join(r"Packages\Microsoft.4297127D64EC6_8wekyb3d8bbwe\LocalCache\Local\runtime"),
                );
            }
        } else {
            let sdkman = env_path("SDKMAN_DIR").or_else(|| home.as_ref().map(|h| h.join(".sdkman")));
            let asdf = env_path("ASDF_DATA_DIR").or_else(|| home.as_ref().map(|h| h.join(".asdf")));
            let gradle = env_path("GRADLE_USER_HOME").or_else(|| home.as_ref().map(|h| h.join(".gradle")));
            if let Some(p) = sdkman {
                user.push(p.join("candidates").join("java"));
            }
            if let Some(p) = asdf {
                user.push(p.join("installs").join("java"));
            }
            if let Some(p) = gradle {
                user.push(p.join("jdks"));
            }
            if cfg!(target_os = "macos") {
                common.extend(
                    ["/Library/Java/JavaVirtualMachines", "/System/Library/Java/JavaVirtualMachines", "/opt/homebrew/opt", "/usr/local/opt"]
                        .map(PathBuf::from),
                );
                common.push(PathBuf::from("/Library/Internet Plug-Ins"));
                if let Some(h) = &home {
                    user.push(h.join("Library/Java/JavaVirtualMachines"));
                    runtimes.push(h.join("Library/Application Support/minecraft/runtime"));
                }
            } else {
                common.extend(
                    [
                        "/usr/java",
                        "/usr/lib/jvm",
                        "/usr/lib64/jvm",
                        "/usr/lib32/jvm",
                        "/usr/lib",
                        "/usr/lib64",
                        "/opt",
                        "/opt/jdk",
                        "/opt/jdks",
                        "/opt/ibm",
                        "/app/jdk",
                    ]
                    .map(PathBuf::from),
                );
                if let Some(h) = &home {
                    runtimes.push(h.join(".minecraft/runtime"));
                }
            }
        }
        Self {
            managed_dir: Some(managed_dir.into()),
            java_home: env_path("JAVA_HOME"),
            path_var: std::env::var_os("PATH"),
            explicit,
            user_parent_dirs: user,
            common_parent_dirs: common,
            minecraft_runtime_dirs: runtimes,
            query_system: true,
        }
    }
}

/// Collects candidates from every source without running Java. Deduplicates by canonical path;
/// the first source wins (order: managed, registry, JAVA_HOME, common, user, PATH).
pub fn discover_candidates(opts: &DiscoverOptions) -> Vec<Candidate> {
    let mut c = Collector::default();
    if let Some(dir) = &opts.managed_dir {
        for child in subdirs(dir) {
            let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.starts_with('.') {
                c.add_home(&child, JavaSource::Managed);
            }
        }
    }
    if opts.query_system {
        #[cfg(windows)]
        for home in crate::registry::java_homes() {
            c.add_home(&home, JavaSource::Registry);
        }
        #[cfg(target_os = "macos")]
        for home in macos_java_home() {
            c.add_home(&home, JavaSource::Common);
        }
    }
    if let Some(h) = &opts.java_home {
        c.add_home(h, JavaSource::JavaHome);
    }
    for parent in &opts.common_parent_dirs {
        add_children(&mut c, parent, JavaSource::Common);
    }
    for root in &opts.minecraft_runtime_dirs {
        for bin in find_bin_dirs(root) {
            c.add_bin(&java_in_bin(&bin), JavaSource::Common);
        }
    }
    for p in &opts.explicit {
        if p.is_file() {
            c.add_bin(p, JavaSource::User);
        } else {
            c.add_home(p, JavaSource::User);
        }
    }
    for parent in &opts.user_parent_dirs {
        add_children(&mut c, parent, JavaSource::User);
    }
    if let Some(path) = &opts.path_var {
        for dir in std::env::split_paths(path) {
            let bin = java_in_bin(&dir);
            if cfg!(target_os = "macos") && bin == Path::new("/usr/bin/java") {
                // Stub that opens an install dialog when no JVM is installed.
                continue;
            }
            c.add_bin(&bin, JavaSource::Path);
        }
    }
    c.out
}

#[derive(Default)]
struct Collector {
    seen: HashSet<PathBuf>,
    out: Vec<Candidate>,
}

impl Collector {
    fn add_bin(&mut self, bin: &Path, source: JavaSource) -> bool {
        if !bin.is_file() {
            return false;
        }
        let canon = canonical(bin);
        if self.seen.insert(canon.clone()) {
            self.out.push(Candidate { probe_bin: canon, source });
        }
        true
    }

    /// Tries the known layouts of a `JAVA_HOME`.
    fn add_home(&mut self, home: &Path, source: JavaSource) {
        let layouts = [
            home.join("bin"),
            home.join("jre").join("bin"),
            home.join("Contents").join("Home").join("bin"),
            home.join("Contents").join("Home").join("jre").join("bin"),
            home.join("jre.bundle").join("Contents").join("Home").join("bin"),
            home.join("libexec").join("openjdk.jdk").join("Contents").join("Home").join("bin"),
            home.join("current").join("bin"),
            home.to_owned(),
        ];
        for bin_dir in layouts {
            if self.add_bin(&java_in_bin(&bin_dir), source) {
                return;
            }
        }
    }
}

/// Name filter for generic folders (`/usr/lib`, `/opt`, Homebrew, Scoop): only Java-looking entries.
fn looks_like_java_dir(parent: &Path, name: &str) -> bool {
    let generic = ["/usr/lib", "/usr/lib64", "/opt", "/opt/homebrew/opt", "/usr/local/opt", "/Library/Internet Plug-Ins"];
    let parent_is_generic = generic.iter().any(|g| parent == Path::new(g))
        || parent.ends_with(Path::new("scoop").join("apps"));
    if !parent_is_generic {
        return true;
    }
    let n = name.to_ascii_lowercase();
    ["jdk", "jre", "java", "openjdk", "openj9", "temurin", "zulu", "corretto", "liberica", "javaapplet"]
        .iter()
        .any(|k| n.contains(k))
}

fn add_children(c: &mut Collector, parent: &Path, source: JavaSource) {
    for child in subdirs(parent) {
        let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if looks_like_java_dir(parent, name) {
            c.add_home(&child, source);
        }
    }
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    v.sort();
    v
}

/// Bounded recursive search for `bin` folders that contain `java`.
fn find_bin_dirs(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_owned(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        visited += 1;
        if visited > RUNTIME_SCAN_MAX_DIRS {
            break;
        }
        if dir.file_name().is_some_and(|n| n == "bin") && java_in_bin(&dir).is_file() {
            out.push(dir);
            continue;
        }
        if depth >= RUNTIME_SCAN_DEPTH {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            // `file_type` does not follow symlinks: avoids cycles.
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push((e.path(), depth + 1));
            }
        }
    }
    out.sort();
    out
}

/// Canonical path, without the Windows verbatim (`\\?\`) prefix when possible.
pub(crate) fn canonical(p: &Path) -> PathBuf {
    let c = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    #[cfg(windows)]
    {
        let s = c.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\")
            && !rest.starts_with("UNC\\")
        {
            return PathBuf::from(rest);
        }
    }
    c
}

/// Parses `/usr/libexec/java_home -V` output (printed to stderr), returning the `JAVA_HOME`s.
/// Format: `    21.0.1 (arm64) "Eclipse Adoptium" - "OpenJDK 21.0.1" /Library/Java/.../Contents/Home`.
pub fn parse_java_home_v(output: &str) -> Vec<PathBuf> {
    output
        .lines()
        .filter(|l| l.starts_with(' ') || l.starts_with('\t'))
        .filter_map(|l| l.rfind(" /").map(|i| PathBuf::from(l[i + 1..].trim())))
        .collect()
}

#[cfg(target_os = "macos")]
fn macos_java_home() -> Vec<PathBuf> {
    let Ok(out) = std::process::Command::new("/usr/libexec/java_home")
        .arg("-V")
        .stdin(std::process::Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    parse_java_home_v(&text)
}

/// Discovers and validates Java installations. Reuses `cache_path` (`<data>/java/detected.json`)
/// for binaries whose identity (path + size + mtime) did not change.
/// Candidates that fail or time out are omitted (and remembered in the cache).
pub async fn detect_installs(opts: &DiscoverOptions, cache_path: &Path) -> Vec<JavaInstall> {
    let opts_owned = opts.clone();
    let cache_owned = cache_path.to_owned();
    let Ok((candidates, mut cache)) = tokio::task::spawn_blocking(move || {
        (discover_candidates(&opts_owned), DetectCache::load(&cache_owned))
    })
    .await
    else {
        return Vec::new();
    };

    let mut resolved = Vec::new();
    let mut pending = Vec::new();
    for cand in candidates {
        let Some(fp) = Fingerprint::of(&cand.probe_bin) else { continue };
        match cache.get(&cand.probe_bin, &fp) {
            Some(outcome) => resolved.push((cand, outcome.clone())),
            None => pending.push((cand, fp)),
        }
    }
    let dirty = !pending.is_empty();
    let probed: Vec<_> = futures::stream::iter(pending)
        .map(|(cand, fp)| async move {
            let outcome = probe_java(&cand.probe_bin, PROBE_TIMEOUT).await.map_err(|e| e.to_string());
            (cand, fp, outcome)
        })
        .buffer_unordered(PROBE_PARALLEL)
        .collect()
        .await;
    for (cand, fp, outcome) in probed {
        if let Err(e) = &outcome {
            tracing::debug!(java = %cand.probe_bin.display(), error = %e, "invalid Java candidate");
        }
        cache.put(&cand.probe_bin, fp, outcome.clone());
        resolved.push((cand, outcome));
    }
    if dirty {
        cache.prune();
        if let Err(e) = cache.save(cache_path) {
            tracing::warn!(error = %e, "could not save the detected Java cache");
        }
    }

    let mut installs: Vec<JavaInstall> = resolved
        .into_iter()
        .filter_map(|(cand, outcome)| outcome.ok().map(|p| p.into_install(&cand.probe_bin, cand.source)))
        .collect();
    installs.sort_by(|a, b| b.major.cmp(&a.major).then(a.source.cmp(&b.source)).then(a.path.cmp(&b.path)));
    installs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_java(home: &Path) -> PathBuf {
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = java_in_bin(&bin);
        std::fs::write(&exe, b"fake").unwrap();
        exe
    }

    #[test]
    fn finds_and_dedupes_candidates() {
        let tmp = tempfile::tempdir().unwrap();
        let managed = tmp.path().join("java");
        fake_java(&managed.join("mojang-21-windows-x64"));
        std::fs::create_dir_all(managed.join(".staging-x")).unwrap();
        fake_java(&managed.join(".staging-x"));
        let jdks = tmp.path().join("jdks");
        let jdk17 = jdks.join("jdk-17");
        fake_java(&jdk17);
        // JAVA_HOME points at the same install as ~/.jdks: it must appear once, as JavaHome.
        let runtime = tmp.path().join("runtime");
        fake_java(&runtime.join("java-runtime-delta").join("windows-x64").join("java-runtime-delta"));
        let opts = DiscoverOptions {
            managed_dir: Some(managed),
            java_home: Some(jdk17.clone()),
            path_var: Some(std::env::join_paths([jdk17.join("bin")]).unwrap()),
            user_parent_dirs: vec![jdks],
            minecraft_runtime_dirs: vec![runtime],
            ..Default::default()
        };
        let c = discover_candidates(&opts);
        let sources: Vec<_> = c.iter().map(|c| c.source).collect();
        assert_eq!(sources, vec![JavaSource::Managed, JavaSource::JavaHome, JavaSource::Common], "{c:?}");
    }

    #[test]
    fn parses_java_home_v_output() {
        let out = "Matching Java Virtual Machines (2):\n    21.0.1 (arm64) \"Eclipse Adoptium\" - \"OpenJDK 21.0.1\" /Library/Java/JavaVirtualMachines/temurin-21.jdk/Contents/Home\n    1.8.0_402 (x86_64) \"Azul Systems, Inc.\" - \"Zulu 8\" /Library/Java/JavaVirtualMachines/zulu-8.jdk/Contents/Home\n/Library/Java/JavaVirtualMachines/temurin-21.jdk/Contents/Home\n";
        let homes = parse_java_home_v(out);
        assert_eq!(homes.len(), 2);
        assert_eq!(homes[0], PathBuf::from("/Library/Java/JavaVirtualMachines/temurin-21.jdk/Contents/Home"));
    }
}
