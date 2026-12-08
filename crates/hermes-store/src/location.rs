//! Where Hermes keeps its data (`docs/01-architecture.md` §5.1).
//!
//! By default the data, configuration and cache folders live **next to the executable**
//! (`<exe dir>/data`, `<exe dir>/config`, `<exe dir>/cache`). The choice can be changed and is
//! remembered in a small bootstrap file next to the executable, [`BOOTSTRAP_FILE`]:
//!
//! ```toml
//! schema_version = 1
//! location = "exe-dir"        # or "system" (OS folders) or "custom"
//! # path = "D:\\Games\\Hermes" # only for "custom": data/config/cache are created under it
//! ```
//!
//! Resolution order ([`resolve`]):
//!
//! 1. `HERMES_DATA_DIR` ([`DATA_DIR_ENV`]): everything under that root (tests, power users).
//! 2. The bootstrap file, when present and valid.
//! 3. A legacy portable copy (`portable.txt` + `<exe dir>/data/config`): the old layout is kept.
//! 4. `<exe dir>/data` already exists: next to the executable.
//! 5. The executable's folder is writable: next to the executable. If the OS folders already hold
//!    data from an older version, they stay in use for this session and a [`MigrationOffer`] asks
//!    the user to move them or to keep them (remembered in the bootstrap file).
//! 6. Otherwise (e.g. installed under `Program Files`): the OS folders, with a [`Fallback`] notice.
//!
//! [`plan_move`] + [`execute_move`] move the three folders to another location (rename when
//! possible, else copy then delete), with progress, cancellation and rollback.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{DataDirs, Result, StoreError, io_err, write_atomic};

/// Environment variable overriding the data root (everything under one folder).
pub const DATA_DIR_ENV: &str = "HERMES_DATA_DIR";
/// Bootstrap file next to the executable that remembers the data location.
pub const BOOTSTRAP_FILE: &str = "hermes.toml";
/// Marker of the portable zip (also read by `hermes-update`). Older versions kept everything
/// under `<exe dir>/data` (config and cache included) when it was present.
pub const PORTABLE_MARKER: &str = "portable.txt";
/// The bootstrap file is tiny; anything bigger is not ours.
const BOOTSTRAP_MAX_BYTES: u64 = 64 * 1024;
const BOOTSTRAP_VERSION: u32 = 1;
/// Upper bound of entries visited when looking for existing data (startup must stay fast).
const DATA_PROBE_MAX_ENTRIES: usize = 20_000;

/// Location stored in the bootstrap file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocationChoice {
    /// `<exe dir>/data`, `<exe dir>/config`, `<exe dir>/cache`.
    ExeDir,
    /// OS folders (`%LOCALAPPDATA%\HermesClient`, `%APPDATA%\HermesClient`, XDG...).
    System,
    /// `<path>/data`, `<path>/config`, `<path>/cache`.
    Custom,
}

/// Contents of [`BOOTSTRAP_FILE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bootstrap {
    #[serde(default = "bootstrap_version")]
    pub schema_version: u32,
    pub location: LocationChoice,
    /// Base folder for [`LocationChoice::Custom`]. A relative path is relative to the
    /// executable's folder (portable drives).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

fn bootstrap_version() -> u32 {
    BOOTSTRAP_VERSION
}

impl Bootstrap {
    pub fn exe_dir() -> Self {
        Self { schema_version: BOOTSTRAP_VERSION, location: LocationChoice::ExeDir, path: None }
    }

    pub fn system() -> Self {
        Self { schema_version: BOOTSTRAP_VERSION, location: LocationChoice::System, path: None }
    }

    pub fn custom(base: impl Into<PathBuf>) -> Self {
        Self { schema_version: BOOTSTRAP_VERSION, location: LocationChoice::Custom, path: Some(base.into()) }
    }

    /// Parses and validates the file contents.
    pub fn parse(text: &str) -> std::result::Result<Self, String> {
        let b: Bootstrap = toml::from_str(text).map_err(|e| e.to_string())?;
        match (b.location, &b.path) {
            (LocationChoice::Custom, None) => Err("location = \"custom\" requires `path`".to_owned()),
            (LocationChoice::Custom, Some(p)) if p.as_os_str().is_empty() => Err("`path` is empty".to_owned()),
            _ => Ok(b),
        }
    }

    /// Reads `<exe_dir>/hermes.toml`. `Ok(None)` when it does not exist.
    pub fn load(exe_dir: &Path) -> Result<Option<Self>> {
        let path = exe_dir.join(BOOTSTRAP_FILE);
        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(StoreError::Io { path, source: e }),
        };
        if !meta.is_file() || meta.len() > BOOTSTRAP_MAX_BYTES {
            return Err(StoreError::Toml { path, message: "not a bootstrap file".to_owned() });
        }
        let text = std::fs::read_to_string(&path).map_err(io_err(&path))?;
        Self::parse(&text).map(Some).map_err(|message| StoreError::Toml { path, message })
    }

    /// Writes `<exe_dir>/hermes.toml` atomically (with an explanatory header).
    pub fn save(&self, exe_dir: &Path) -> Result<()> {
        let path = exe_dir.join(BOOTSTRAP_FILE);
        let body = toml::to_string_pretty(self)
            .map_err(|e| StoreError::Toml { path: path.clone(), message: e.to_string() })?;
        let text = format!(
            "# Hermes Client: where the launcher keeps its data (written by Hermes).\n\
             # location = \"exe-dir\" (folders next to hermes.exe), \"system\" (OS folders) or \"custom\" (`path`).\n\
             # Change it from Settings > Downloads and storage > Folders, which also moves the files.\n\n{body}"
        );
        write_atomic(&path, text.as_bytes())
    }

    /// Base folder of a custom location (relative paths are relative to `exe_dir`).
    fn custom_base(&self, exe_dir: &Path) -> Option<PathBuf> {
        let p = self.path.as_ref()?;
        Some(if p.is_absolute() { p.clone() } else { exe_dir.join(p) })
    }
}

/// Where the data of this session lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// `HERMES_DATA_DIR` (everything under that root).
    Override(PathBuf),
    /// Next to the executable (the default).
    ExeDir(PathBuf),
    /// Portable copy from an older version: `<exe dir>/data` holds `config/` and `cache/` too.
    LegacyPortable(PathBuf),
    /// Folders under a base chosen by the user.
    Custom(PathBuf),
    /// OS folders.
    System,
}

/// Why the default location could not be used (show a one-time notice).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fallback {
    /// The executable's folder is read-only for this user (e.g. under `Program Files`).
    ExeDirNotWritable(PathBuf),
    /// The custom folder of the bootstrap file is missing or read-only (unplugged drive...).
    CustomUnavailable(PathBuf),
}

/// Data from an older version found in the OS folders while the new default location is empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationOffer {
    /// Where the data is (and stays for this session).
    pub from: DataDirs,
    /// The new default location (next to the executable).
    pub to: DataDirs,
}

/// Result of [`resolve`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// Folders to use in this session.
    pub dirs: DataDirs,
    pub location: Location,
    /// Folder of the executable (where the bootstrap file lives).
    pub exe_dir: Option<PathBuf>,
    pub fallback: Option<Fallback>,
    pub migration: Option<MigrationOffer>,
    /// The bootstrap file exists but could not be read (it was ignored).
    pub bootstrap_error: Option<String>,
    /// The executable's folder accepts new files (probed once at startup). Changing the location
    /// needs it: the choice is saved in the bootstrap file there.
    pub exe_dir_writable: bool,
}

impl Resolved {
    /// `true` when the location can be changed from the UI: not forced by `HERMES_DATA_DIR`, and
    /// the bootstrap file next to the executable can be written.
    pub fn can_relocate(&self) -> bool {
        self.exe_dir.is_some() && self.exe_dir_writable && !matches!(self.location, Location::Override(_))
    }

    /// Bootstrap entry that selects `target` (used after moving the data there).
    pub fn bootstrap_for(&self, target: &Target) -> Bootstrap {
        match target {
            Target::ExeDir => Bootstrap::exe_dir(),
            Target::System => Bootstrap::system(),
            Target::Custom(base) => Bootstrap::custom(base.clone()),
        }
    }

    /// Path of the bootstrap file (when the executable's folder is known).
    pub fn bootstrap_path(&self) -> Option<PathBuf> {
        self.exe_dir.as_ref().map(|d| d.join(BOOTSTRAP_FILE))
    }

    /// The new default location is writable and differs from the current one.
    pub fn can_move_to_exe_dir(&self) -> bool {
        self.can_relocate() && !matches!(self.location, Location::ExeDir(_))
    }
}

/// Destination of a move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    ExeDir,
    System,
    Custom(PathBuf),
}

impl Target {
    /// Folders of this target.
    pub fn dirs(&self, env: &Environment) -> Option<DataDirs> {
        match self {
            Target::ExeDir => env.exe_dir.as_deref().map(DataDirs::beside),
            Target::System => env.system.clone(),
            Target::Custom(base) => Some(DataDirs::beside(base)),
        }
    }
}

/// Inputs of [`resolve`] (the process environment, or fixtures in tests).
#[derive(Debug, Clone, Default)]
pub struct Environment {
    /// `HERMES_DATA_DIR`.
    pub override_root: Option<PathBuf>,
    /// Folder of the running executable.
    pub exe_dir: Option<PathBuf>,
    /// OS folders (`None` when the home directory is unknown).
    pub system: Option<DataDirs>,
}

impl Environment {
    /// The current process: `HERMES_DATA_DIR`, `current_exe()` and the OS folders.
    pub fn current() -> Self {
        Self {
            override_root: std::env::var_os(DATA_DIR_ENV).filter(|v| !v.is_empty()).map(PathBuf::from),
            exe_dir: std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)),
            system: DataDirs::system().ok(),
        }
    }
}

/// Resolves the folders of this session (see the module docs for the order). Only reads the disk,
/// except for a short write probe in the executable's folder.
pub fn resolve(env: &Environment) -> Result<Resolved> {
    let system = || env.system.clone().ok_or(StoreError::NoHomeDir);
    let writable = env.override_root.is_none() && env.exe_dir.as_deref().is_some_and(is_writable_dir);
    let resolved = |dirs, location, fallback| Resolved {
        dirs,
        location,
        exe_dir: env.exe_dir.clone(),
        fallback,
        migration: None,
        bootstrap_error: None,
        exe_dir_writable: writable,
    };
    if let Some(root) = &env.override_root {
        return Ok(resolved(DataDirs::at(root), Location::Override(root.clone()), None));
    }
    let Some(exe_dir) = env.exe_dir.as_deref() else {
        return Ok(resolved(system()?, Location::System, None));
    };

    let mut bootstrap_error = None;
    match Bootstrap::load(exe_dir) {
        Ok(Some(b)) => {
            let r = match b.location {
                LocationChoice::System => resolved(system()?, Location::System, None),
                LocationChoice::ExeDir if writable => {
                    resolved(DataDirs::beside(exe_dir), Location::ExeDir(exe_dir.to_owned()), None)
                }
                LocationChoice::ExeDir => {
                    resolved(system()?, Location::System, Some(Fallback::ExeDirNotWritable(exe_dir.to_owned())))
                }
                LocationChoice::Custom => {
                    // `parse` guarantees a path for custom locations.
                    let base = b.custom_base(exe_dir).unwrap_or_else(|| exe_dir.to_owned());
                    if is_usable_base(&base) {
                        resolved(DataDirs::beside(&base), Location::Custom(base), None)
                    } else {
                        resolved(system()?, Location::System, Some(Fallback::CustomUnavailable(base)))
                    }
                }
            };
            return Ok(r);
        }
        Ok(None) => {}
        Err(e) => bootstrap_error = Some(e.to_string()),
    }
    let with_error = |mut r: Resolved| {
        r.bootstrap_error = bootstrap_error.clone();
        r
    };

    let data = exe_dir.join("data");
    if exe_dir.join(PORTABLE_MARKER).is_file() && data.join("config").is_dir() && !exe_dir.join("config").exists() {
        return Ok(with_error(resolved(DataDirs::at(&data), Location::LegacyPortable(exe_dir.to_owned()), None)));
    }
    if data.is_dir() && writable {
        return Ok(with_error(resolved(DataDirs::beside(exe_dir), Location::ExeDir(exe_dir.to_owned()), None)));
    }
    if !writable {
        let fallback = Some(Fallback::ExeDirNotWritable(exe_dir.to_owned()));
        return Ok(with_error(resolved(system()?, Location::System, fallback)));
    }
    if let Some(sys) = env.system.clone().filter(has_user_data) {
        let mut r = resolved(sys.clone(), Location::System, None);
        r.migration = Some(MigrationOffer { from: sys, to: DataDirs::beside(exe_dir) });
        return Ok(with_error(r));
    }
    Ok(with_error(resolved(DataDirs::beside(exe_dir), Location::ExeDir(exe_dir.to_owned()), None)))
}

/// Whether `dir` exists and this user can create files in it (short-lived probe file).
pub fn is_writable_dir(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let probe = dir.join(format!(".hermes-write-probe-{}-{nanos}", std::process::id()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// A custom base can be used when it exists (or can be created) and is writable.
fn is_usable_base(base: &Path) -> bool {
    if !base.is_dir() {
        // Only create it when its parent exists: an unplugged drive must not be "recreated".
        let parent_ok = base.parent().is_some_and(Path::is_dir);
        if !parent_ok || std::fs::create_dir(base).is_err() {
            return false;
        }
    }
    is_writable_dir(base)
}

/// Whether `dirs` holds data worth keeping: `config.toml` or any file under the data root.
pub fn has_user_data(dirs: &DataDirs) -> bool {
    dirs.config_file().is_file() || contains_file(&dirs.root)
}

fn contains_file(dir: &Path) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > DATA_PROBE_MAX_ENTRIES {
                // A huge tree of empty folders is not something we created; treat it as data.
                return true;
            }
            match e.file_type() {
                Ok(ft) if ft.is_dir() => stack.push(e.path()),
                Ok(_) => return true,
                Err(_) => {}
            }
        }
    }
    false
}

/// Marker in the config folder: the fallback notice was already shown.
pub fn fallback_notice_marker(dirs: &DataDirs) -> PathBuf {
    dirs.config.join(".location-notice-shown")
}

// ---------------------------------------------------------------------------------------------
// Moving the data
// ---------------------------------------------------------------------------------------------

/// Errors of [`plan_move`] / [`execute_move`].
#[derive(Debug, thiserror::Error)]
pub enum MoveError {
    #[error("the data already lives in that location")]
    SameLocation,
    #[error("cannot move {from} into {to}: one folder contains the other")]
    Nested { from: PathBuf, to: PathBuf },
    #[error("the destination {0} is not empty")]
    DestinationNotEmpty(PathBuf),
    #[error("the destination {0} is not writable")]
    NotWritable(PathBuf),
    #[error("the move was cancelled")]
    Cancelled,
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl hermes_core::Localize for MoveError {
    fn message(&self) -> hermes_core::Message {
        use hermes_core::Message;
        let p = |p: &Path| p.display().to_string();
        match self {
            MoveError::SameLocation => Message::new("store-move-same-location"),
            MoveError::Nested { to, .. } => Message::new("store-move-nested").arg("path", p(to)),
            MoveError::DestinationNotEmpty(d) => Message::new("store-move-not-empty").arg("path", p(d)),
            MoveError::NotWritable(d) => Message::new("store-move-not-writable").arg("path", p(d)),
            MoveError::Cancelled => Message::new("store-move-cancelled"),
            MoveError::Io { path, .. } => Message::new("store-io-error").arg("path", p(path)),
        }
    }
}

fn move_io(path: &Path) -> impl FnOnce(std::io::Error) -> MoveError + '_ {
    move |source| MoveError::Io { path: path.to_owned(), source }
}

/// One folder to move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovePair {
    pub from: PathBuf,
    pub to: PathBuf,
    pub bytes: u64,
    pub files: u64,
}

/// What [`execute_move`] will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovePlan {
    pub from: DataDirs,
    pub to: DataDirs,
    /// Folders that exist at the source and differ from their destination.
    pub pairs: Vec<MovePair>,
    pub total_bytes: u64,
    pub total_files: u64,
}

/// Progress of [`execute_move`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MoveProgress {
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
}

impl MoveProgress {
    pub fn fraction(&self) -> f32 {
        if self.bytes_total == 0 {
            if self.files_total == 0 { 1.0 } else { self.files_done as f32 / self.files_total as f32 }
        } else {
            (self.bytes_done as f64 / self.bytes_total as f64) as f32
        }
    }
}

/// Lexically normalized absolute path (`.`/`..` removed). The deepest existing ancestor is
/// canonicalized so that `C:\a\..\b`, different casing on Windows, and links compare equal.
fn normalize(p: &Path) -> PathBuf {
    let mut lexical = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                lexical.pop();
            }
            Component::CurDir => {}
            other => lexical.push(other.as_os_str()),
        }
    }
    let mut existing = lexical.as_path();
    let mut tail = Vec::new();
    loop {
        if let Ok(canon) = std::fs::canonicalize(existing) {
            let mut out = canon;
            for t in tail.iter().rev() {
                out.push(t);
            }
            return out;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_owned());
                existing = parent;
            }
            _ => return lexical,
        }
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    normalize(a) == normalize(b)
}

/// `a` is inside `b` or `b` inside `a` (and they differ).
fn nested(a: &Path, b: &Path) -> bool {
    let (a, b) = (normalize(a), normalize(b));
    a != b && (a.starts_with(&b) || b.starts_with(&a))
}

/// Nearest existing ancestor of `p` (itself included).
fn existing_ancestor(p: &Path) -> Option<&Path> {
    p.ancestors().find(|a| a.is_dir())
}

fn dir_is_empty(p: &Path) -> std::io::Result<bool> {
    Ok(std::fs::read_dir(p)?.next().is_none())
}

/// Bytes and files under `dir` (symlinks are counted, not followed).
fn measure(dir: &Path, cancel: &dyn Fn() -> bool) -> std::result::Result<(u64, u64), MoveError> {
    let (mut bytes, mut files) = (0u64, 0u64);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if cancel() {
            return Err(MoveError::Cancelled);
        }
        for e in std::fs::read_dir(&d).map_err(move_io(&d))? {
            let e = e.map_err(move_io(&d))?;
            let ft = e.file_type().map_err(move_io(&e.path()))?;
            if ft.is_dir() {
                stack.push(e.path());
            } else {
                files += 1;
                if ft.is_file() {
                    bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                }
            }
        }
    }
    Ok((bytes, files))
}

/// Checks that `from` can be moved to `to` and measures it. Never writes.
pub fn plan_move(
    from: &DataDirs,
    to: &DataDirs,
    cancel: &dyn Fn() -> bool,
) -> std::result::Result<MovePlan, MoveError> {
    let candidates = [(&from.root, &to.root), (&from.config, &to.config), (&from.cache, &to.cache)];
    let mut pairs = Vec::new();
    for (src, dst) in candidates {
        if same_path(src, dst) || !src.exists() {
            continue;
        }
        pairs.push((src.clone(), dst.clone()));
    }
    if pairs.is_empty() {
        return Err(MoveError::SameLocation);
    }
    // No destination may be inside any source (or the reverse): a recursive copy into itself, or
    // deleting the destination together with the source.
    let sources = [&from.root, &from.config, &from.cache];
    for (_, dst) in &pairs {
        for src in sources {
            if nested(src, dst) {
                return Err(MoveError::Nested { from: src.clone(), to: dst.clone() });
            }
        }
    }
    let mut out = Vec::new();
    let (mut total_bytes, mut total_files) = (0, 0);
    for (src, dst) in pairs {
        if dst.exists() {
            let empty = dst.is_dir() && dir_is_empty(&dst).map_err(move_io(&dst))?;
            if !empty {
                return Err(MoveError::DestinationNotEmpty(dst));
            }
        }
        match existing_ancestor(&dst) {
            Some(a) if is_writable_dir(a) => {}
            _ => return Err(MoveError::NotWritable(dst)),
        }
        let (bytes, files) = measure(&src, cancel)?;
        total_bytes += bytes;
        total_files += files;
        out.push(MovePair { from: src, to: dst, bytes, files });
    }
    Ok(MovePlan { from: from.clone(), to: to.clone(), pairs: out, total_bytes, total_files })
}

#[derive(Debug)]
enum Op {
    Renamed { from: PathBuf, to: PathBuf },
    Copied { from: PathBuf, to: PathBuf },
}

/// A finished move whose sources are still in place when they were copied. [`commit`] deletes
/// them (after the caller persisted the new location); [`rollback`] restores the previous state.
///
/// [`commit`]: MoveTransaction::commit
/// [`rollback`]: MoveTransaction::rollback
#[derive(Debug)]
#[must_use = "commit or roll back the move"]
pub struct MoveTransaction {
    ops: Vec<Op>,
}

impl MoveTransaction {
    /// Whether every folder was moved with a rename (same volume).
    pub fn renamed_only(&self) -> bool {
        self.ops.iter().all(|o| matches!(o, Op::Renamed { .. }))
    }

    /// Deletes the copied sources and empty parents (`%LOCALAPPDATA%\HermesClient`). Returns the
    /// paths that could not be removed (files in use...): the move itself succeeded.
    pub fn commit(self) -> Vec<PathBuf> {
        let mut leftovers = Vec::new();
        for op in &self.ops {
            let from = match op {
                Op::Copied { from, .. } => {
                    if let Err(e) = std::fs::remove_dir_all(from) {
                        tracing::warn!(path = %from.display(), "could not remove the old data folder: {e}");
                        leftovers.push(from.clone());
                    }
                    from
                }
                Op::Renamed { from, .. } => from,
            };
            if let Some(parent) = from.parent()
                && dir_is_empty(parent).unwrap_or(false)
            {
                let _ = std::fs::remove_dir(parent);
            }
        }
        leftovers
    }

    /// Undoes the move: renames back, or deletes the copies (the sources were never touched).
    pub fn rollback(self) -> std::result::Result<(), MoveError> {
        undo(self.ops)
    }
}

fn undo(ops: Vec<Op>) -> std::result::Result<(), MoveError> {
    let mut first_err = None;
    for op in ops.into_iter().rev() {
        let r = match &op {
            Op::Renamed { from, to } => std::fs::rename(to, from).map_err(move_io(to)),
            Op::Copied { to, .. } => std::fs::remove_dir_all(to).map_err(move_io(to)),
        };
        if let Err(e) = r {
            tracing::error!("rollback of {op:?} failed: {e}");
            first_err.get_or_insert(e);
        }
    }
    first_err.map_or(Ok(()), Err)
}

/// Moves every pair of `plan`: a rename when source and destination are on the same volume, else
/// a copy (sources are deleted only by [`MoveTransaction::commit`]). On error or cancellation
/// everything done so far is undone. Blocking.
pub fn execute_move(
    plan: &MovePlan,
    cancel: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(MoveProgress),
) -> std::result::Result<MoveTransaction, MoveError> {
    let mut state =
        MoveProgress { bytes_done: 0, bytes_total: plan.total_bytes, files_done: 0, files_total: plan.total_files };
    progress(state);
    let mut ops = Vec::new();
    for pair in &plan.pairs {
        let step = move_pair(pair, cancel, &mut state, progress);
        match step {
            Ok(op) => ops.push(op),
            Err(e) => {
                if let Err(re) = undo(ops) {
                    tracing::error!("could not undo a failed move: {re}");
                }
                return Err(e);
            }
        }
    }
    Ok(MoveTransaction { ops })
}

fn move_pair(
    pair: &MovePair,
    cancel: &dyn Fn() -> bool,
    state: &mut MoveProgress,
    progress: &mut dyn FnMut(MoveProgress),
) -> std::result::Result<Op, MoveError> {
    if cancel() {
        return Err(MoveError::Cancelled);
    }
    let (src, dst) = (&pair.from, &pair.to);
    if dst.exists() {
        // `plan_move` checked it is an empty folder; a rename needs it gone.
        std::fs::remove_dir(dst).map_err(move_io(dst))?;
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(move_io(parent))?;
    }
    if std::fs::rename(src, dst).is_ok() {
        state.bytes_done += pair.bytes;
        state.files_done += pair.files;
        progress(*state);
        return Ok(Op::Renamed { from: src.clone(), to: dst.clone() });
    }
    // Another volume, or something inside is in use: copy instead.
    match copy_tree(src, dst, cancel, state, progress) {
        Ok(()) => Ok(Op::Copied { from: src.clone(), to: dst.clone() }),
        Err(e) => {
            if let Err(re) = std::fs::remove_dir_all(dst) {
                tracing::warn!(path = %dst.display(), "could not remove a partial copy: {re}");
            }
            Err(e)
        }
    }
}

fn copy_tree(
    src: &Path,
    dst: &Path,
    cancel: &dyn Fn() -> bool,
    state: &mut MoveProgress,
    progress: &mut dyn FnMut(MoveProgress),
) -> std::result::Result<(), MoveError> {
    std::fs::create_dir_all(dst).map_err(move_io(dst))?;
    let mut stack = vec![(src.to_path_buf(), dst.to_path_buf())];
    while let Some((from_dir, to_dir)) = stack.pop() {
        for e in std::fs::read_dir(&from_dir).map_err(move_io(&from_dir))? {
            if cancel() {
                return Err(MoveError::Cancelled);
            }
            let e = e.map_err(move_io(&from_dir))?;
            let from = e.path();
            let to = to_dir.join(e.file_name());
            let ft = e.file_type().map_err(move_io(&from))?;
            if ft.is_dir() {
                std::fs::create_dir(&to).map_err(move_io(&to))?;
                stack.push((from, to));
                continue;
            }
            if ft.is_symlink() {
                copy_symlink(&from, &to)?;
            } else {
                let n = std::fs::copy(&from, &to).map_err(move_io(&from))?;
                state.bytes_done += n;
            }
            state.files_done += 1;
            progress(*state);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_symlink(from: &Path, to: &Path) -> std::result::Result<(), MoveError> {
    let target = std::fs::read_link(from).map_err(move_io(from))?;
    std::os::unix::fs::symlink(target, to).map_err(move_io(to))
}

#[cfg(not(unix))]
fn copy_symlink(from: &Path, _to: &Path) -> std::result::Result<(), MoveError> {
    // Hermes never creates links in its data folders on Windows.
    tracing::warn!(path = %from.display(), "symbolic link skipped while moving the data");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never() -> bool {
        false
    }

    fn env(exe: &Path, system: &Path) -> Environment {
        Environment { override_root: None, exe_dir: Some(exe.to_owned()), system: Some(DataDirs::beside(system)) }
    }

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        // Spaces and non-ASCII characters on purpose.
        let exe = t.path().join("Programs").join("Hermes Client Ünïcödé");
        let sys = t.path().join("AppData Ção").join("HermesClient");
        std::fs::create_dir_all(&exe).unwrap();
        (t, exe, sys)
    }

    fn write(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn env_override_wins_over_everything() {
        let (t, exe, sys) = fixture();
        Bootstrap::system().save(&exe).unwrap();
        let mut e = env(&exe, &sys);
        e.override_root = Some(t.path().join("override"));
        let r = resolve(&e).unwrap();
        assert_eq!(r.location, Location::Override(t.path().join("override")));
        assert_eq!(r.dirs, DataDirs::at(t.path().join("override")));
        assert!(!r.can_relocate());
    }

    #[test]
    fn fresh_install_uses_the_exe_dir() {
        let (_t, exe, sys) = fixture();
        let r = resolve(&env(&exe, &sys)).unwrap();
        assert_eq!(r.location, Location::ExeDir(exe.clone()));
        assert_eq!(r.dirs.root, exe.join("data"));
        assert_eq!(r.dirs.config, exe.join("config"));
        assert_eq!(r.dirs.cache, exe.join("cache"));
        assert!(r.fallback.is_none() && r.migration.is_none());
        assert!(!exe.join(BOOTSTRAP_FILE).exists(), "resolution never writes the bootstrap file");
    }

    #[test]
    fn existing_exe_dir_data_wins_over_old_system_data() {
        let (_t, exe, sys) = fixture();
        std::fs::create_dir_all(exe.join("data")).unwrap();
        write(&sys.join("data").join("accounts.json"), "{}");
        let r = resolve(&env(&exe, &sys)).unwrap();
        assert_eq!(r.location, Location::ExeDir(exe));
        assert!(r.migration.is_none());
    }

    #[test]
    fn old_system_data_is_offered_for_migration_and_kept_meanwhile() {
        let (_t, exe, sys) = fixture();
        write(&sys.join("data").join("instances").join("a").join("instance.toml"), "x");
        let r = resolve(&env(&exe, &sys)).unwrap();
        assert_eq!(r.location, Location::System);
        assert_eq!(r.dirs, DataDirs::beside(&sys));
        assert!(r.can_relocate() && r.can_move_to_exe_dir());
        let offer = r.migration.unwrap();
        assert_eq!(offer.from, DataDirs::beside(&sys));
        assert_eq!(offer.to, DataDirs::beside(&exe));
    }

    #[test]
    fn empty_system_skeleton_is_not_data() {
        let (_t, exe, sys) = fixture();
        DataDirs::beside(&sys).ensure().unwrap();
        let r = resolve(&env(&exe, &sys)).unwrap();
        assert_eq!(r.location, Location::ExeDir(exe));
        assert!(r.migration.is_none());
        let mut dirs = DataDirs::beside(&sys);
        assert!(!has_user_data(&dirs));
        write(&dirs.config_file(), "");
        assert!(has_user_data(&dirs));
        dirs.config = sys.join("elsewhere");
        assert!(!has_user_data(&dirs));
    }

    #[test]
    fn bootstrap_choices_are_honored() {
        let (t, exe, sys) = fixture();
        write(&sys.join("data").join("accounts.json"), "{}");
        Bootstrap::system().save(&exe).unwrap();
        let r = resolve(&env(&exe, &sys)).unwrap();
        assert_eq!((r.location, r.migration), (Location::System, None), "keeping the old location is remembered");

        let base = t.path().join("Jogos Ação").join("Hermes");
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        Bootstrap::custom(&base).save(&exe).unwrap();
        let r = resolve(&env(&exe, &sys)).unwrap();
        assert_eq!(r.location, Location::Custom(base.clone()));
        assert_eq!(r.dirs, DataDirs::beside(&base));
        assert!(base.is_dir(), "a custom base whose parent exists is created");

        Bootstrap::custom("rel dir").save(&exe).unwrap();
        let r = resolve(&env(&exe, &sys)).unwrap();
        assert_eq!(r.location, Location::Custom(exe.join("rel dir")), "relative to the exe dir");

        Bootstrap::exe_dir().save(&exe).unwrap();
        assert_eq!(resolve(&env(&exe, &sys)).unwrap().location, Location::ExeDir(exe.clone()));
    }

    #[test]
    fn unavailable_custom_location_falls_back_with_a_notice() {
        let (t, exe, sys) = fixture();
        let gone = t.path().join("unplugged drive").join("Hermes");
        Bootstrap::custom(&gone).save(&exe).unwrap();
        let r = resolve(&env(&exe, &sys)).unwrap();
        assert_eq!(r.location, Location::System);
        assert_eq!(r.fallback, Some(Fallback::CustomUnavailable(gone.clone())));
        assert!(!gone.exists(), "a missing drive is never recreated");
    }

    #[test]
    fn invalid_bootstrap_is_ignored_and_reported() {
        let (_t, exe, sys) = fixture();
        write(&exe.join(BOOTSTRAP_FILE), "location = \"custom\"\n");
        let r = resolve(&env(&exe, &sys)).unwrap();
        assert_eq!(r.location, Location::ExeDir(exe.clone()));
        assert!(r.bootstrap_error.is_some());
        write(&exe.join(BOOTSTRAP_FILE), &"#".repeat(BOOTSTRAP_MAX_BYTES as usize + 1));
        assert!(resolve(&env(&exe, &sys)).unwrap().bootstrap_error.is_some(), "oversized file");
    }

    #[test]
    fn bootstrap_parsing() {
        assert_eq!(Bootstrap::parse("location = \"exe-dir\"").unwrap(), Bootstrap::exe_dir());
        assert_eq!(Bootstrap::parse("schema_version = 1\nlocation = \"system\"").unwrap(), Bootstrap::system());
        assert_eq!(
            Bootstrap::parse("location = \"custom\"\npath = 'D:\\Jogos\\Hermes Client'\nfuture = 1").unwrap(),
            Bootstrap::custom("D:\\Jogos\\Hermes Client"),
            "unknown keys are ignored (forward compatible)"
        );
        assert!(Bootstrap::parse("location = \"custom\"").is_err());
        assert!(Bootstrap::parse("location = \"custom\"\npath = \"\"").is_err());
        assert!(Bootstrap::parse("location = \"cloud\"").is_err());
        assert!(Bootstrap::parse("").is_err());
        let dir = tempfile::tempdir().unwrap();
        let b = Bootstrap::custom(dir.path().join("Ünï cödé"));
        b.save(dir.path()).unwrap();
        assert_eq!(Bootstrap::load(dir.path()).unwrap(), Some(b));
        let text = std::fs::read_to_string(dir.path().join(BOOTSTRAP_FILE)).unwrap();
        assert!(text.starts_with("# Hermes Client"));
    }

    #[test]
    fn legacy_portable_layout_is_kept() {
        let (_t, exe, sys) = fixture();
        write(&exe.join(PORTABLE_MARKER), "");
        write(&exe.join("data").join("config").join("config.toml"), "");
        let r = resolve(&env(&exe, &sys)).unwrap();
        assert_eq!(r.location, Location::LegacyPortable(exe.clone()));
        assert_eq!(r.dirs, DataDirs::at(exe.join("data")));
        // A fresh portable zip (marker only) uses the new layout.
        let (_t2, exe2, sys2) = fixture();
        write(&exe2.join(PORTABLE_MARKER), "");
        assert_eq!(resolve(&env(&exe2, &sys2)).unwrap().dirs, DataDirs::beside(&exe2));
    }

    #[cfg(windows)]
    #[test]
    fn read_only_exe_dir_falls_back_to_the_system_folders() {
        // A folder whose DACL denies file creation to everyone, like `Program Files` for a user.
        let (_t, exe, sys) = fixture();
        let deny = std::process::Command::new("icacls").arg(&exe).args(["/deny", "*S-1-1-0:(WD,AD)"]).output().unwrap();
        assert!(deny.status.success(), "{}", String::from_utf8_lossy(&deny.stderr));
        write(&sys.join("data").join("accounts.json"), "{}");
        let r = resolve(&env(&exe, &sys));
        let _ = std::process::Command::new("icacls").arg(&exe).args(["/remove:d", "*S-1-1-0"]).output();
        let r = r.unwrap();
        assert_eq!(r.location, Location::System);
        assert_eq!(r.dirs, DataDirs::beside(&sys));
        assert_eq!(r.fallback, Some(Fallback::ExeDirNotWritable(exe)));
        assert!(r.migration.is_none(), "nothing to offer when the new location is read-only");
        assert!(!r.can_relocate() && !r.can_move_to_exe_dir(), "the choice could not be saved");
    }

    #[test]
    fn writability_probe_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_writable_dir(dir.path()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(!is_writable_dir(&dir.path().join("missing")));
    }

    fn populate(dirs: &DataDirs) {
        write(&dirs.root.join("instances").join("Minha Instância").join("instance.toml"), "name = 'x'");
        write(&dirs.root.join("instances").join("a").join(".hermes").join("acl-ledger.json"), "{}");
        write(&dirs.root.join("secrets.vault"), "0123456789");
        write(&dirs.config_file(), "[appearance]\n");
        write(&dirs.cache.join("http").join("x"), "cached");
    }

    #[test]
    fn plan_measures_and_validates() {
        let (t, _exe, sys) = fixture();
        let from = DataDirs::beside(&sys);
        populate(&from);
        let to = DataDirs::beside(t.path().join("Novo Local"));
        let plan = plan_move(&from, &to, &never).unwrap();
        assert_eq!(plan.pairs.len(), 3);
        assert_eq!(plan.total_files, 5);
        assert_eq!(plan.total_bytes, 10 + 2 + 10 + 13 + 6);

        assert!(matches!(plan_move(&from, &from, &never), Err(MoveError::SameLocation)));
        let inside = DataDirs::beside(from.root.join("sub"));
        assert!(matches!(plan_move(&from, &inside, &never), Err(MoveError::Nested { .. })));
        let parent = DataDirs::at(&sys);
        assert!(matches!(plan_move(&from, &parent, &never), Err(MoveError::Nested { .. })));

        write(&to.config.join("config.toml"), "");
        assert!(matches!(plan_move(&from, &to, &never), Err(MoveError::DestinationNotEmpty(p)) if p == to.config));
        std::fs::remove_file(to.config.join("config.toml")).unwrap();
        assert!(plan_move(&from, &to, &never).is_ok(), "an empty destination folder is fine");
        assert!(matches!(plan_move(&from, &to, &|| true), Err(MoveError::Cancelled)));
    }

    #[test]
    fn plan_skips_folders_that_stay_in_place() {
        // Moving only the config: the OS layout keeps `data` and `cache` under one base.
        let (t, _exe, _sys) = fixture();
        let base = t.path().join("Local").join("HermesClient");
        let from = DataDirs {
            root: base.join("data"),
            config: t.path().join("Roaming").join("HermesClient").join("config"),
            cache: base.join("cache"),
        };
        populate(&from);
        let plan = plan_move(&from, &DataDirs::beside(&base), &never).unwrap();
        assert_eq!(plan.pairs.len(), 1);
        assert_eq!(plan.pairs[0].to, base.join("config"));
    }

    fn read_all(dirs: &DataDirs) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        for (tag, base) in [("data", &dirs.root), ("config", &dirs.config), ("cache", &dirs.cache)] {
            let mut stack = vec![base.clone()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    if e.file_type().unwrap().is_dir() {
                        stack.push(e.path());
                    } else {
                        let rel = Path::new(tag).join(e.path().strip_prefix(base).unwrap());
                        out.push((rel, std::fs::read_to_string(e.path()).unwrap()));
                    }
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn move_renames_and_commit_cleans_up() {
        let (t, _exe, sys) = fixture();
        let from = DataDirs::beside(&sys);
        populate(&from);
        let before = read_all(&from);
        let to = DataDirs::beside(t.path().join("Hermes Client çãõ"));
        let plan = plan_move(&from, &to, &never).unwrap();
        let mut last = MoveProgress::default();
        let tx = execute_move(&plan, &never, &mut |p| last = p).unwrap();
        assert!(tx.renamed_only(), "same volume: rename");
        assert_eq!(last.fraction(), 1.0);
        assert_eq!(read_all(&to), before);
        assert!(tx.commit().is_empty());
        assert!(!from.root.exists() && !from.config.exists());
        assert!(!sys.exists(), "the empty parent of the old folders is removed");
    }

    #[test]
    fn copy_path_and_rollback_restore_the_source() {
        let (t, _exe, sys) = fixture();
        let from = DataDirs::beside(&sys);
        populate(&from);
        let before = read_all(&from);
        let to = DataDirs::beside(t.path().join("dest"));
        let plan = plan_move(&from, &to, &never).unwrap();

        // Copy fallback (what happens across volumes), then roll back.
        let mut state =
            MoveProgress { bytes_total: plan.total_bytes, files_total: plan.total_files, ..Default::default() };
        copy_tree(&plan.pairs[0].from, &plan.pairs[0].to, &never, &mut state, &mut |_| {}).unwrap();
        let tx = MoveTransaction {
            ops: vec![Op::Copied { from: plan.pairs[0].from.clone(), to: plan.pairs[0].to.clone() }],
        };
        assert!(!tx.renamed_only());
        tx.rollback().unwrap();
        assert!(!to.root.exists());
        assert_eq!(read_all(&from), before);

        // Renames are undone as well.
        let tx = execute_move(&plan, &never, &mut |_| {}).unwrap();
        tx.rollback().unwrap();
        assert_eq!(read_all(&from), before);
        assert!(!to.root.exists() && !to.config.exists() && !to.cache.exists());
    }

    #[test]
    fn copy_then_commit_deletes_the_source() {
        let (t, _exe, sys) = fixture();
        let from = DataDirs::beside(&sys);
        populate(&from);
        let before = read_all(&from);
        let to = DataDirs::beside(t.path().join("dest"));
        let plan = plan_move(&from, &to, &never).unwrap();
        let mut ops = Vec::new();
        let mut state = MoveProgress::default();
        for p in &plan.pairs {
            copy_tree(&p.from, &p.to, &never, &mut state, &mut |_| {}).unwrap();
            ops.push(Op::Copied { from: p.from.clone(), to: p.to.clone() });
        }
        assert_eq!(state.bytes_done, plan.total_bytes);
        assert_eq!(state.files_done, plan.total_files);
        assert!(MoveTransaction { ops }.commit().is_empty());
        assert_eq!(read_all(&to), before);
        assert!(!from.root.exists());
    }

    #[test]
    fn cancelled_copy_leaves_no_partial_destination() {
        let (t, _exe, sys) = fixture();
        let from = DataDirs::beside(&sys);
        populate(&from);
        let to = DataDirs::beside(t.path().join("dest"));
        let plan = plan_move(&from, &to, &never).unwrap();
        let pair = &plan.pairs[0];
        std::fs::create_dir_all(&pair.to).unwrap();
        // Simulate the copy fallback being cancelled after the first file.
        let calls = std::cell::Cell::new(0);
        let cancel = || {
            calls.set(calls.get() + 1);
            calls.get() > 2
        };
        let mut state = MoveProgress::default();
        let r = copy_tree(&pair.from, &pair.to, &cancel, &mut state, &mut |_| {});
        assert!(matches!(r, Err(MoveError::Cancelled)));
        // `move_pair` removes the partial copy; mirror that here and check the source is intact.
        std::fs::remove_dir_all(&pair.to).unwrap();
        assert!(from.root.join("secrets.vault").is_file());
        // A cancelled `execute_move` undoes earlier renames.
        let n = std::cell::Cell::new(0);
        let cancel_second = || {
            n.set(n.get() + 1);
            n.get() > 1
        };
        assert!(matches!(execute_move(&plan, &cancel_second, &mut |_| {}), Err(MoveError::Cancelled)));
        assert!(from.root.join("secrets.vault").is_file());
        assert!(!to.root.exists());
    }
}
