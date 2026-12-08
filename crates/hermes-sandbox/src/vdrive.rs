//! Virtual drive: exposes the Hermes data root through a per-logon-session
//! drive letter while sandboxed games run (architecture decision "option A").
//!
//! Why: the JDK's Windows `Path.toRealPath()` calls `FindFirstFile` on every
//! path component, so it needs *list* rights on every ancestor directory. An
//! AppContainer cannot list `C:\` or `C:\Users\<user>`, which breaks JDK 24+
//! (`java.security` is loaded through `toRealPath`) and Fabric/mods that call
//! `toRealPath()` on the game directory. Mapping the data root to `Z:\` (same
//! mechanism as `subst`, `DefineDosDeviceW`, no admin rights) makes the data
//! root the drive root; Hermes owns that folder and grants the container SID
//! "list this folder only" on it and on the intermediate folders.
//!
//! - [`VirtualDrive::acquire`] maps the root (or reuses the current mapping)
//!   and returns a [`VirtualDriveGuard`]; mappings are reference counted per
//!   root inside this process and removed when the last guard drops.
//! - [`VirtualDrive::cleanup_stale`] removes mappings to the root left behind by
//!   a crashed launcher (call it at startup).
//! - Mappings are per logon session, so several Hermes processes (the app and a
//!   test, two app windows) may share one. Each process holds a kernel-object
//!   *lease* on the mappings it uses, and neither `cleanup_stale` nor the last
//!   guard of a process removes a mapping another live process still leases
//!   (Windows: `windows::vdrive` module docs).
//! - [`DriveMapping`] is the pure path translation (host path ⇄ drive path),
//!   independent of the OS so it can be unit-tested everywhere.
//!
//! On Linux/macOS there is no drive letter: the guard maps paths to themselves.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::SandboxError;

/// Letters tried, in order (from `Z:` downwards; `A:`–`C:` are never used).
pub const CANDIDATE_LETTERS: &[char] = &[
    'Z', 'Y', 'X', 'W', 'V', 'U', 'T', 'S', 'R', 'Q', 'P', 'O', 'N', 'M', 'L', 'K', 'J', 'I', 'H', 'G', 'F', 'E', 'D',
];

/// A host folder exposed as the root of a drive letter. Pure path translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveMapping {
    /// Upper-case drive letter (`'Z'`).
    pub letter: char,
    /// Normalized host folder (absolute, no `\\?\` prefix, no trailing separator).
    pub host_root: PathBuf,
}

impl DriveMapping {
    pub fn new(letter: char, host_root: impl Into<PathBuf>) -> Self {
        let root = normalize_host_root(&host_root.into().to_string_lossy());
        Self { letter: letter.to_ascii_uppercase(), host_root: PathBuf::from(root) }
    }

    /// `Z:\`.
    pub fn drive_root(&self) -> PathBuf {
        PathBuf::from(format!("{}:\\", self.letter))
    }

    /// `Z:` (DOS device name).
    pub fn device_name(&self) -> String {
        format!("{}:", self.letter)
    }

    /// NT target stored by `DefineDosDeviceW` for this mapping (`\??\C:\data`).
    pub fn nt_target(&self) -> String {
        nt_target_for(&self.host_root.to_string_lossy())
    }

    /// Host path → drive path (`C:\data\libraries\x.jar` → `Z:\libraries\x.jar`).
    /// `None` when `host` is not inside the root. Case-insensitive, accepts `/`
    /// and the `\\?\` prefix.
    pub fn to_drive(&self, host: &Path) -> Option<PathBuf> {
        let rest = self.relative(host)?;
        Some(PathBuf::from(format!("{}:\\{}", self.letter, rest.replace('/', "\\"))))
    }

    /// `host` relative to the root. The root is canonical (long names), so when the plain
    /// comparison fails the path is canonicalized too: `host` may be spelled with 8.3 short
    /// names (`C:\Users\RUNNER~1\...`) or through a symlink. Only the longest existing ancestor
    /// is canonicalized, so paths that do not exist yet still map.
    fn relative(&self, host: &Path) -> Option<String> {
        let root = self.host_root.to_string_lossy();
        let s = strip_verbatim(&host.to_string_lossy());
        if let Some(rest) = strip_root_ci(&s, &root) {
            return Some(rest.to_owned());
        }
        let canon = canonicalize_existing_prefix(host)?;
        let c = strip_verbatim(&canon.to_string_lossy());
        strip_root_ci(&c, &root).map(str::to_owned)
    }

    /// Drive path → host path (`Z:\libraries\x.jar` → `C:\data\libraries\x.jar`).
    /// `None` for paths on other drives.
    pub fn to_host(&self, drive: &Path) -> Option<PathBuf> {
        let s = strip_verbatim(&drive.to_string_lossy()).replace('/', "\\");
        let mut chars = s.chars();
        let letter = chars.next()?;
        if !letter.eq_ignore_ascii_case(&self.letter) || chars.next() != Some(':') {
            return None;
        }
        let rest = chars.as_str().trim_start_matches('\\');
        if !chars.as_str().is_empty() && !chars.as_str().starts_with('\\') {
            // `Z:foo` (drive-relative) is not supported.
            return None;
        }
        let root = self.host_root.to_string_lossy();
        Some(if rest.is_empty() { PathBuf::from(root.as_ref()) } else { PathBuf::from(format!("{root}\\{rest}")) })
    }

    /// Maps `host` when it is inside the root; otherwise returns it unchanged.
    pub fn map_or_keep(&self, host: &Path) -> PathBuf {
        self.to_drive(host).unwrap_or_else(|| host.to_path_buf())
    }

    /// Host directories between the root (inclusive) and `host` (exclusive),
    /// i.e. the folders the container must be able to *list* so that
    /// `toRealPath()` works on `host` through the drive. Empty when `host` is
    /// outside the root.
    pub fn listable_ancestors(&self, host: &Path) -> Vec<PathBuf> {
        let root = self.host_root.to_string_lossy().into_owned();
        let Some(rest) = self.relative(host) else { return Vec::new() };
        let parts: Vec<&str> = rest.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
        let mut out = vec![PathBuf::from(&root)];
        let mut cur = root;
        for p in parts.iter().take(parts.len().saturating_sub(1)) {
            cur = format!("{cur}\\{p}");
            out.push(PathBuf::from(&cur));
        }
        if parts.is_empty() {
            // `host` is the root itself: nothing above it needs listing.
            out.clear();
        }
        out
    }
}

/// The mapping (of several independent roots, e.g. the data root and a system
/// JDK home) whose root contains `host`; the most specific root wins when
/// roots are nested.
pub fn mapping_for<'a>(mappings: &'a [DriveMapping], host: &Path) -> Option<&'a DriveMapping> {
    mappings.iter().filter(|m| m.to_drive(host).is_some()).max_by_key(|m| m.host_root.as_os_str().len())
}

/// Host path → drive path through whichever mapping contains it (see
/// [`mapping_for`]); unchanged when no root contains it.
pub fn map_any(mappings: &[DriveMapping], host: &Path) -> PathBuf {
    mapping_for(mappings, host).map_or_else(|| host.to_path_buf(), |m| m.map_or_keep(host))
}

/// Drive path → host path through the mapping of its drive letter; `None` when
/// the path is not on any of the drives.
pub fn host_any(mappings: &[DriveMapping], drive: &Path) -> Option<PathBuf> {
    mappings.iter().find_map(|m| m.to_host(drive))
}

/// Strips `\\?\` (and turns `\\?\UNC\server` into `\\server`).
fn strip_verbatim(s: &str) -> String {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        s.to_owned()
    }
}

/// Normalized host root: no verbatim prefix, `\` separators, no trailing
/// separator (except for a bare `C:\`, which is kept as `C:`).
pub(crate) fn normalize_host_root(s: &str) -> String {
    let s = strip_verbatim(s).replace('/', "\\");
    s.trim_end_matches('\\').to_owned()
}

pub(crate) fn nt_target_for(host_root: &str) -> String {
    let root = normalize_host_root(host_root);
    match root.strip_prefix(r"\\") {
        Some(unc) => format!(r"\??\UNC\{unc}"),
        None => format!(r"\??\{root}"),
    }
}

/// If `s` is `root` or below it (component boundary), returns the remainder
/// without the leading separator. Case-insensitive.
fn strip_root_ci<'a>(s: &'a str, root: &str) -> Option<&'a str> {
    let root = root.trim_end_matches(['\\', '/']);
    let mut sc = s.char_indices();
    for rc in root.chars() {
        let (_, c) = sc.next()?;
        let same = if rc == '\\' || rc == '/' { c == '\\' || c == '/' } else { c.to_lowercase().eq(rc.to_lowercase()) };
        if !same {
            return None;
        }
    }
    match sc.next() {
        None => Some(""),
        Some((i, '\\' | '/')) => Some(s[i + 1..].trim_start_matches(['\\', '/'])),
        Some(_) => None,
    }
}

// ------------------------------------------------------------------ registry

struct Entry {
    mapping: DriveMapping,
    count: usize,
    /// This process' cross-process claim on the mapping (`None` in unit tests).
    lease: Option<os::Lease>,
}

/// Per-process bookkeeping of mapped roots (independent roots, one letter
/// each, reference counted). Pure: the OS call is injected so the logic is
/// unit-tested without touching drive letters.
#[derive(Default)]
struct Registry {
    entries: HashMap<String, Entry>,
}

impl Registry {
    /// Letters this process currently maps (never offered to another root).
    fn letters(&self) -> Vec<char> {
        self.entries.values().map(|e| e.mapping.letter).collect()
    }

    /// Reuses the mapping of `key` or creates one with `map(host, reserved_letters)`.
    /// `Ok(None)`: the platform has no drive letters.
    fn acquire(
        &mut self,
        key: &str,
        host: &Path,
        map: impl FnOnce(&Path, &[char]) -> Result<Option<DriveMapping>, SandboxError>,
    ) -> Result<Option<DriveMapping>, SandboxError> {
        if let Some(e) = self.entries.get_mut(key) {
            e.count += 1;
            return Ok(Some(e.mapping.clone()));
        }
        let reserved = self.letters();
        let Some(mapping) = map(host, &reserved)? else { return Ok(None) };
        if reserved.contains(&mapping.letter) {
            return Err(SandboxError::Unsupported(format!(
                "drive letter {}: is already used by another virtual drive of this process",
                mapping.letter
            )));
        }
        self.entries.insert(key.to_owned(), Entry { mapping: mapping.clone(), count: 1, lease: None });
        Ok(Some(mapping))
    }

    /// Attaches this process' lease to the entry of `key`.
    fn set_lease(&mut self, key: &str, lease: os::Lease) {
        if let Some(e) = self.entries.get_mut(key) {
            e.lease = Some(lease);
        }
    }

    /// Drops one reference; returns the mapping (and its lease) when it was the
    /// last one (to unmap unless another process still leases it).
    fn release(&mut self, key: &str) -> Option<(DriveMapping, Option<os::Lease>)> {
        let e = self.entries.get_mut(key)?;
        e.count = e.count.saturating_sub(1);
        if e.count > 0 {
            return None;
        }
        self.entries.remove(key).map(|e| (e.mapping, e.lease))
    }

    fn get(&self, key: &str) -> Option<&DriveMapping> {
        self.entries.get(key).map(|e| &e.mapping)
    }
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn registry() -> MutexGuard<'static, Option<Registry>> {
    // No critical section leaves the map half-updated; keep going after a foreign panic.
    REGISTRY.lock().unwrap_or_else(|p| p.into_inner())
}

fn key_of(root: &Path) -> String {
    normalize_host_root(&root.to_string_lossy()).to_lowercase()
}

/// Canonical form of the data root used as the mapping target.
/// Canonicalizes the longest existing ancestor of `path` and re-appends the rest.
fn canonicalize_existing_prefix(path: &Path) -> Option<PathBuf> {
    let mut tail = Vec::new();
    let mut cur = path;
    loop {
        if let Ok(c) = std::fs::canonicalize(cur) {
            return Some(tail.iter().rev().fold(c, |acc: PathBuf, p| acc.join(p)));
        }
        tail.push(cur.file_name()?.to_owned());
        cur = cur.parent()?;
    }
}

fn canonical_root(root: &Path) -> Result<PathBuf, SandboxError> {
    let canon = std::fs::canonicalize(root)?;
    if !canon.is_dir() {
        return Err(SandboxError::InvalidPlan(format!("virtual drive root is not a directory: {}", root.display())));
    }
    Ok(PathBuf::from(normalize_host_root(&canon.to_string_lossy())))
}

/// Entry point (see the module docs).
pub struct VirtualDrive;

impl VirtualDrive {
    /// Maps `root` to a free drive letter (or reuses the existing mapping of
    /// this process / a stale one left by a previous run) and returns a guard.
    /// The mapping is removed when the last guard for `root` drops.
    ///
    /// On non-Windows platforms the guard is an identity mapping.
    pub fn acquire(root: &Path) -> Result<VirtualDriveGuard, SandboxError> {
        let host = canonical_root(root)?;
        let key = key_of(&host);
        let mut reg = registry();
        let reg = reg.get_or_insert_with(Registry::default);
        if reg.get(&key).is_some() {
            let mapping = reg.acquire(&key, &host, |_, _| Ok(None))?;
            return Ok(VirtualDriveGuard { key, mapping });
        }
        // First use in this process: map (or adopt) and lease atomically with
        // respect to the other Hermes processes of the logon session.
        let _lock = os::lock()?;
        let Some(mapping) = reg.acquire(&key, &host, os::map)? else {
            return Ok(VirtualDriveGuard { key: String::new(), mapping: None });
        };
        match os::lease(&mapping) {
            Ok(lease) => reg.set_lease(&key, lease),
            // The game still works; only the protection against another
            // launcher's cleanup is lost.
            Err(e) => tracing::warn!(letter = %mapping.letter, error = %e, "could not take the virtual drive lease"),
        }
        tracing::info!(letter = %mapping.letter, root = %host.display(), "virtual drive mapped");
        Ok(VirtualDriveGuard { key, mapping: Some(mapping) })
    }

    /// Removes drive mappings pointing at `root` that this process does not
    /// use and that no other live Hermes process leases (left by a crashed
    /// launcher, or a plain `subst`). Returns the letters removed.
    /// Call once at startup; safe to call while other launchers run.
    pub fn cleanup_stale(root: &Path) -> Result<Vec<char>, SandboxError> {
        let host = match canonical_root(root) {
            Ok(h) => h,
            Err(SandboxError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let key = key_of(&host);
        let reg = registry();
        if reg.as_ref().is_some_and(|r| r.get(&key).is_some()) {
            return Ok(Vec::new());
        }
        let _lock = os::lock()?;
        os::remove_all_for(&host)
    }

    /// Current mapping of `root` in this process, if any.
    pub fn current(root: &Path) -> Option<DriveMapping> {
        let key = key_of(&canonical_root(root).ok()?);
        registry().as_ref()?.get(&key).cloned()
    }
}

/// Keeps the drive mapped. Cheap to hold; drop it when the game exits.
#[derive(Debug)]
pub struct VirtualDriveGuard {
    key: String,
    mapping: Option<DriveMapping>,
}

impl VirtualDriveGuard {
    /// Drive letter (`None` on platforms without drive letters).
    pub fn letter(&self) -> Option<char> {
        self.mapping.as_ref().map(|m| m.letter)
    }

    /// The pure mapping (pass it to `SpawnOptions::virtual_drive`).
    pub fn mapping(&self) -> Option<&DriveMapping> {
        self.mapping.as_ref()
    }

    /// Host path → path on the drive (unchanged if outside the root or without a drive).
    pub fn map(&self, host: &Path) -> PathBuf {
        match &self.mapping {
            Some(m) => m.map_or_keep(host),
            None => host.to_path_buf(),
        }
    }

    /// Whether `host` is inside the mapped root.
    pub fn contains(&self, host: &Path) -> bool {
        self.mapping.as_ref().is_some_and(|m| m.to_drive(host).is_some())
    }
}

impl Drop for VirtualDriveGuard {
    fn drop(&mut self) {
        if self.mapping.is_none() {
            return;
        }
        // Unmap while holding the lock: a concurrent `acquire` of the same root
        // must not adopt a definition that is about to be removed.
        let mut reg = registry();
        let Some((mapping, lease)) = reg.as_mut().and_then(|r| r.release(&self.key)) else { return };
        let lock = os::lock();
        drop(lease);
        if let Err(e) = lock {
            // Leaving it mapped is the safe side: the next `cleanup_stale` or
            // `acquire` of any Hermes process deals with it.
            tracing::warn!(letter = %mapping.letter, error = %e, "virtual drive kept: could not take the lock");
            return;
        }
        if os::leased_elsewhere(&mapping) {
            tracing::info!(letter = %mapping.letter, "virtual drive kept: still used by another Hermes process");
            return;
        }
        match os::unmap(&mapping) {
            Ok(()) => tracing::info!(letter = %mapping.letter, "virtual drive removed"),
            Err(e) => tracing::warn!(letter = %mapping.letter, error = %e, "failed to remove virtual drive"),
        }
    }
}

#[cfg(windows)]
mod os {
    pub use crate::windows::vdrive::{Lease, lease, lock, map, remove_all_for, unmap};

    /// Does another process lease `m`? (This process' own lease is already dropped.)
    pub fn leased_elsewhere(m: &super::DriveMapping) -> bool {
        crate::windows::vdrive::leased(m.letter, &m.nt_target())
    }
}

#[cfg(not(windows))]
mod os {
    use std::path::Path;

    use super::DriveMapping;
    use crate::SandboxError;

    pub fn map(_host: &Path, _reserved: &[char]) -> Result<Option<DriveMapping>, SandboxError> {
        Ok(None)
    }

    pub fn unmap(_m: &DriveMapping) -> Result<(), SandboxError> {
        Ok(())
    }

    pub fn remove_all_for(_host: &Path) -> Result<Vec<char>, SandboxError> {
        Ok(Vec::new())
    }

    #[derive(Debug)]
    pub struct Lease;

    pub struct Lock;

    pub fn lease(_m: &DriveMapping) -> Result<Lease, SandboxError> {
        Ok(Lease)
    }

    pub fn lock() -> Result<Lock, SandboxError> {
        Ok(Lock)
    }

    pub fn leased_elsewhere(_m: &DriveMapping) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m() -> DriveMapping {
        DriveMapping::new('z', r"C:\Users\Me\AppData\Local\HermesClient\")
    }

    #[test]
    fn normalizes_root() {
        let m = m();
        assert_eq!(m.letter, 'Z');
        assert_eq!(m.host_root, PathBuf::from(r"C:\Users\Me\AppData\Local\HermesClient"));
        assert_eq!(m.nt_target(), r"\??\C:\Users\Me\AppData\Local\HermesClient");
        assert_eq!(DriveMapping::new('Y', r"\\?\C:\data").host_root, PathBuf::from(r"C:\data"));
        assert_eq!(nt_target_for(r"\\?\UNC\srv\share\data"), r"\??\UNC\srv\share\data");
        assert_eq!(m.drive_root(), PathBuf::from(r"Z:\"));
        assert_eq!(m.device_name(), "Z:");
    }

    #[test]
    fn host_to_drive() {
        let m = m();
        let p = |s: &str| m.to_drive(Path::new(s)).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(
            p(r"C:\Users\Me\AppData\Local\HermesClient\libraries\a\b.jar").as_deref(),
            Some(r"Z:\libraries\a\b.jar")
        );
        // Case-insensitive, forward slashes, verbatim prefix.
        assert_eq!(p(r"c:/users/me/appdata/local/hermesclient/java/x").as_deref(), Some(r"Z:\java\x"));
        assert_eq!(p(r"\\?\C:\Users\Me\AppData\Local\HermesClient\assets").as_deref(), Some(r"Z:\assets"));
        // The root itself.
        assert_eq!(p(r"C:\Users\Me\AppData\Local\HermesClient").as_deref(), Some(r"Z:\"));
        assert_eq!(p(r"C:\Users\Me\AppData\Local\HermesClient\").as_deref(), Some(r"Z:\"));
        // Not a component boundary / outside.
        assert_eq!(p(r"C:\Users\Me\AppData\Local\HermesClientOther\x"), None);
        assert_eq!(p(r"C:\Program Files\Java\bin\java.exe"), None);
        assert_eq!(p(r"D:\Users\Me\AppData\Local\HermesClient\x"), None);
    }

    #[test]
    fn drive_to_host_roundtrip() {
        let m = m();
        let host = Path::new(r"C:\Users\Me\AppData\Local\HermesClient\instances\a-1\.minecraft");
        let drive = m.to_drive(host).unwrap();
        assert_eq!(drive, PathBuf::from(r"Z:\instances\a-1\.minecraft"));
        assert_eq!(m.to_host(&drive).unwrap(), host);
        assert_eq!(
            m.to_host(Path::new(r"z:/instances")).unwrap(),
            PathBuf::from(r"C:\Users\Me\AppData\Local\HermesClient\instances")
        );
        assert_eq!(m.to_host(Path::new(r"Z:\")).unwrap(), m.host_root);
        assert_eq!(m.to_host(Path::new(r"Y:\instances")), None);
        assert_eq!(m.to_host(Path::new(r"Z:instances")), None);
        assert_eq!(m.map_or_keep(Path::new(r"C:\Windows")), PathBuf::from(r"C:\Windows"));
    }

    #[test]
    fn ancestors_to_list() {
        let m = m();
        let r = r"C:\Users\Me\AppData\Local\HermesClient";
        let a = m.listable_ancestors(Path::new(&format!(r"{r}\instances\abc-1\.minecraft")));
        assert_eq!(
            a,
            vec![
                PathBuf::from(r),
                PathBuf::from(format!(r"{r}\instances")),
                PathBuf::from(format!(r"{r}\instances\abc-1"))
            ]
        );
        assert_eq!(m.listable_ancestors(Path::new(&format!(r"{r}\libraries"))), vec![PathBuf::from(r)]);
        assert!(m.listable_ancestors(Path::new(r)).is_empty());
        assert!(m.listable_ancestors(Path::new(r"C:\Program Files\Java")).is_empty());
    }

    #[test]
    fn unicode_case_insensitive() {
        let m = DriveMapping::new('Z', r"C:\Usuários\JOÃO\Hermes");
        assert_eq!(m.to_drive(Path::new(r"c:\usuários\joão\hermes\x")).unwrap(), PathBuf::from(r"Z:\x"));
    }

    /// Fake OS mapper: first candidate letter not reserved and not in `taken`.
    fn fake(taken: &'static [char]) -> impl Fn(&Path, &[char]) -> Result<Option<DriveMapping>, SandboxError> {
        move |host, reserved| {
            let l = CANDIDATE_LETTERS.iter().copied().find(|l| !reserved.contains(l) && !taken.contains(l));
            Ok(l.map(|l| DriveMapping::new(l, host)))
        }
    }

    #[test]
    fn registry_maps_independent_roots_to_distinct_letters() {
        let mut r = Registry::default();
        let data = Path::new(r"C:\Users\Me\AppData\Local\HermesClient");
        let jdk = Path::new(r"C:\Program Files\Java\jdk-25");
        let a = r.acquire(&key_of(data), data, fake(&[])).unwrap().unwrap();
        let b = r.acquire(&key_of(jdk), jdk, fake(&[])).unwrap().unwrap();
        assert_eq!(a.letter, 'Z');
        assert_eq!(b.letter, 'Y', "the second root never reuses the first root's letter");
        // Same root again: same letter, no OS call.
        let a2 = r.acquire(&key_of(data), data, |_, _| panic!("must reuse")).unwrap().unwrap();
        assert_eq!(a2, a);
        // Case-insensitive key.
        let b2 =
            r.acquire(&key_of(Path::new(r"c:\program files\java\JDK-25\")), jdk, |_, _| panic!("must reuse")).unwrap();
        assert_eq!(b2.unwrap().letter, 'Y');
        // Reference counting is per root.
        let mut release = |k: &str| r.release(k).map(|(m, _)| m);
        assert_eq!(release(&key_of(data)), None);
        assert_eq!(release(&key_of(data)), Some(a.clone()));
        assert_eq!(release(&key_of(data)), None, "already gone");
        assert_eq!(release(&key_of(jdk)), None);
        assert_eq!(r.letters(), vec!['Y']);
        // A third root may now take Z again, but not Y.
        let c = r.acquire("c", Path::new(r"D:\jdk"), fake(&[])).unwrap().unwrap();
        assert_eq!(c.letter, 'Z');
        assert_eq!(r.release(&key_of(jdk)).map(|(m, _)| m), Some(b));
    }

    #[test]
    fn registry_skips_letters_taken_by_the_system_and_rejects_collisions() {
        let mut r = Registry::default();
        let a = r.acquire("a", Path::new(r"C:\a"), fake(&['Z', 'Y'])).unwrap().unwrap();
        assert_eq!(a.letter, 'X');
        // A buggy mapper returning a letter this process already uses is refused.
        let err = r.acquire("b", Path::new(r"C:\b"), |h, _| Ok(Some(DriveMapping::new('X', h)))).unwrap_err();
        assert!(matches!(err, SandboxError::Unsupported(_)));
        assert!(r.get("b").is_none());
        // Platforms without drive letters.
        assert_eq!(r.acquire("c", Path::new("/c"), |_, _| Ok(None)).unwrap(), None);
        assert!(r.get("c").is_none());
    }

    #[test]
    fn translation_across_several_roots() {
        let data = DriveMapping::new('Z', r"C:\Users\Me\AppData\Local\HermesClient");
        let jdk = DriveMapping::new('Y', r"C:\Program Files\Java\jdk-25");
        let nested = DriveMapping::new('X', r"C:\Users\Me\AppData\Local\HermesClient\java\imported-x");
        let all = [data.clone(), jdk.clone(), nested];
        let p = |s: &str| map_any(&all, Path::new(s));
        assert_eq!(p(r"C:\Program Files\Java\jdk-25\bin\javaw.exe"), PathBuf::from(r"Y:\bin\javaw.exe"));
        assert_eq!(p(r"C:\Program Files\Java\jdk-25"), PathBuf::from(r"Y:\"));
        assert_eq!(p(r"C:\Users\Me\AppData\Local\HermesClient\libraries\a.jar"), PathBuf::from(r"Z:\libraries\a.jar"));
        // Most specific root wins.
        assert_eq!(p(r"C:\Users\Me\AppData\Local\HermesClient\java\imported-x\bin"), PathBuf::from(r"X:\bin"));
        // Outside every root: unchanged.
        assert_eq!(
            p(r"C:\Program Files\Java\jdk-21\bin\java.exe"),
            PathBuf::from(r"C:\Program Files\Java\jdk-21\bin\java.exe")
        );
        assert_eq!(
            host_any(&all, Path::new(r"Y:\conf\security")),
            Some(PathBuf::from(r"C:\Program Files\Java\jdk-25\conf\security"))
        );
        assert_eq!(
            host_any(&all, Path::new(r"Z:\instances")),
            Some(PathBuf::from(r"C:\Users\Me\AppData\Local\HermesClient\instances"))
        );
        assert_eq!(host_any(&all, Path::new(r"W:\x")), None);
        assert_eq!(mapping_for(&all, Path::new(r"C:\Program Files\Java\jdk-25\lib")), Some(&jdk));
        assert_eq!(mapping_for(&[data, jdk], Path::new(r"C:\Windows")), None);
        // The JDK home is a drive root: nothing above it needs listing.
        assert!(all[1].listable_ancestors(Path::new(r"C:\Program Files\Java\jdk-25")).is_empty());
        assert_eq!(
            all[1].listable_ancestors(Path::new(r"C:\Program Files\Java\jdk-25\conf\security")),
            vec![PathBuf::from(r"C:\Program Files\Java\jdk-25"), PathBuf::from(r"C:\Program Files\Java\jdk-25\conf")]
        );
    }
}
